use crate::diagnostics::{ConversionDiagnostic, DiagnosticKind, ProtocolIrError};
use crate::hooks::HookRegistry;
use crate::model::{
    CanonicalRequest, CanonicalResponse, CanonicalStreamEvent, ContentPart, ContentPartKind, FinishReason, Item, Message, Reasoning, ReasoningConfig,
    ResponseFormat, ResponseStatus, Role, Sampling, StreamEvent, ToolCall, ToolChoice, ToolChoiceMode, ToolDeclaration, ToolKind, ToolResult, Usage,
};
use crate::registry::ProtocolRegistry;
use crate::schema::schema_for;
use crate::tables::{
    ContentEmbeddedSpec, FieldRule, ItemStreamSource, ItemVariantSpec, NodeRuleSet, Predicate, ReasoningShape, ResponseFormatShape, RuleOp,
    StreamEventVariant, StreamMatch, ToolArgumentsWire, ToolChoiceShape,
};
use crate::types::{Direction, NodeKind, ProtocolId};
use crate::wire::{Extensions, WireObject};
use serde::de::DeserializeOwned;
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

macro_rules! root_decode_apply {
    ($engine:expr, $target:expr, $p:expr, $field:expr, $raw:expr, $dg:expr, $st:expr) => {
        match $target {
            RootDecode::Request(v) => $engine.apply_request_value($p, $field, $raw, v, $dg, $st),
            RootDecode::Response(v) => $engine.apply_response_value($p, $field, $raw, v, $dg, $st),
        }
    };
}
macro_rules! root_decode_nested {
    ($engine:expr, $target:expr, $p:expr, $field:expr, $node:expr, $raw:expr, $dg:expr, $st:expr) => {
        match $target {
            RootDecode::Request(v) => $engine.decode_request_nested($p, $field, $node, $raw, v, $dg, $st),
            RootDecode::Response(v) => $engine.decode_response_nested($p, $field, $node, $raw, v, $dg, $st),
        }
    };
}
macro_rules! root_encode_nested {
    ($engine:expr, $target:expr, $p:expr, $field:expr, $node:expr, $dg:expr, $st:expr) => {
        match $target {
            RootEncode::Request(v) => $engine.encode_request_nested($p, $field, $node, v, $dg, $st),
            RootEncode::Response(v) => $engine.encode_response_nested($p, $field, $node, v, $dg, $st),
        }
    };
}
pub struct ProtocolIrEngine<'a> {
    registry: &'a ProtocolRegistry,
    hooks: &'a HookRegistry,
}

impl<'a> ProtocolIrEngine<'a> {
    pub fn new(registry: &'a ProtocolRegistry, hooks: &'a HookRegistry) -> Self {
        Self { registry, hooks }
    }

    pub fn decode_request(&self, protocol: ProtocolId, bytes: &[u8]) -> Result<DecodeOutcome<CanonicalRequest>, ProtocolIrError> {
        let wire = WireObject::parse(bytes)?;
        let rules = self.registry.node_rules(protocol, Direction::Decode, NodeKind::Request)?;
        let mut value = CanonicalRequest::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut remaining = wire;
        for rule in &rules.rules {
            if !self.predicate_matches(protocol, rule, &remaining)? {
                continue;
            }
            self.decode_request_rule(protocol, rule, &mut value, &mut remaining, &mut diagnostics, &mut stats)?;
        }
        merge_remaining_extensions(&mut value.extensions, remaining, &mut stats);
        Ok(DecodeOutcome { value, diagnostics, stats })
    }

    pub fn encode_request(&self, protocol: ProtocolId, request: CanonicalRequest) -> Result<EncodeOutcome, ProtocolIrError> {
        let rules = self.registry.node_rules(protocol, Direction::Encode, NodeKind::Request)?;
        let mut wire = WireObject::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut request = request;
        for rule in &rules.rules {
            if !self.predicate_matches_encode(protocol, rule)? {
                continue;
            }
            self.encode_request_rule(protocol, rule, &mut request, &mut wire, &mut diagnostics, &mut stats)?;
        }
        self.collect_unsupported_request_diagnostics(protocol, rules, &request, &mut diagnostics)?;
        self.collect_extension_diagnostics(protocol, Direction::Encode, NodeKind::Request, &request.extensions, &mut diagnostics);
        for (key, raw) in request.extensions.into_entries() {
            if let Some(existing) = wire.take(&key) {
                let merged = merge_extension_raw(&existing, raw)?;
                wire.insert_raw(key, merged);
            } else {
                wire.insert_raw(key, raw);
            }
            stats.wire_fields_preserved += 1;
        }
        Ok(EncodeOutcome { wire, diagnostics, stats })
    }

    pub fn decode_response(&self, protocol: ProtocolId, bytes: &[u8]) -> Result<DecodeOutcome<CanonicalResponse>, ProtocolIrError> {
        let wire = WireObject::parse(bytes)?;
        let rules = self.registry.node_rules(protocol, Direction::Decode, NodeKind::Response)?;
        let mut value = CanonicalResponse { status_present: false, ..CanonicalResponse::default() };
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut remaining = wire;
        for rule in &rules.rules {
            if !self.predicate_matches(protocol, rule, &remaining)? {
                continue;
            }
            self.decode_response_rule(protocol, rule, &mut value, &mut remaining, &mut diagnostics, &mut stats)?;
        }
        merge_remaining_extensions(&mut value.extensions, remaining, &mut stats);
        Ok(DecodeOutcome { value, diagnostics, stats })
    }

    pub fn encode_response(&self, protocol: ProtocolId, response: CanonicalResponse) -> Result<EncodeOutcome, ProtocolIrError> {
        let rules = self.registry.node_rules(protocol, Direction::Encode, NodeKind::Response)?;
        let mut wire = WireObject::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut response = response;
        for rule in &rules.rules {
            if !self.predicate_matches_encode(protocol, rule)? {
                continue;
            }
            self.encode_response_rule(protocol, rule, &mut response, &mut wire, &mut diagnostics, &mut stats)?;
        }
        self.collect_unsupported_response_diagnostics(protocol, rules, &response, &mut diagnostics)?;
        self.collect_extension_diagnostics(protocol, Direction::Encode, NodeKind::Response, &response.extensions, &mut diagnostics);
        for (key, raw) in response.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(EncodeOutcome { wire, diagnostics, stats })
    }

    pub fn decode_stream_event(&self, protocol: ProtocolId, bytes: &[u8]) -> Result<DecodeOutcome<CanonicalStreamEvent>, ProtocolIrError> {
        let wire = WireObject::parse(bytes)?;
        let rules = self.registry.node_rules(protocol, Direction::Decode, NodeKind::StreamEvent)?;
        if rules.stream_variants.is_empty() {
            let reason = rules
                .unsupported_all
                .clone()
                .unwrap_or_else(|| "stream_event is not mapped for this protocol".to_owned());
            return Err(ProtocolIrError::Unsupported {
                node: NodeKind::StreamEvent,
                field: "stream_event".to_owned(),
                reason,
            });
        }
        let variant = rules
            .stream_variants
            .iter()
            .find(|variant| self.stream_match_matches(&variant.match_rule, &wire).unwrap_or(false));
        let Some(variant) = variant else {
            let kind = wire.get("type").and_then(parse_optional_string).unwrap_or_else(|| "unknown".to_owned());
            let payload = raw_from_serialize(&wire)?;
            let stats = EngineStats {
                wire_fields_preserved: wire.len(),
                ..EngineStats::default()
            };
            return Ok(DecodeOutcome {
                value: CanonicalStreamEvent {
                    event: StreamEvent::Extension { kind, payload },
                    extensions: Extensions::new(),
                },
                diagnostics: Vec::new(),
                stats,
            });
        };
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        let mut remaining = wire;
        let event = self.decode_stream_variant(protocol, variant, &mut remaining, &mut diagnostics, &mut stats)?;
        let mut extensions = Extensions::new();
        merge_remaining_extensions(&mut extensions, remaining, &mut stats);
        Ok(DecodeOutcome {
            value: CanonicalStreamEvent { event, extensions },
            diagnostics,
            stats,
        })
    }

    pub fn encode_stream_event(&self, protocol: ProtocolId, event: CanonicalStreamEvent) -> Result<EncodeOutcome, ProtocolIrError> {
        let rules = self.registry.node_rules(protocol, Direction::Encode, NodeKind::StreamEvent)?;
        if rules.stream_variants.is_empty() {
            let reason = rules
                .unsupported_all
                .clone()
                .unwrap_or_else(|| "stream_event is not mapped for this protocol".to_owned());
            return Err(ProtocolIrError::Unsupported {
                node: NodeKind::StreamEvent,
                field: "stream_event".to_owned(),
                reason,
            });
        }
        let kind = stream_event_kind(&event.event);
        let variant = rules.stream_variants.iter().find(|variant| variant.kind == kind);
        let Some(variant) = variant else {
            if let StreamEvent::Extension { kind, payload } = &event.event {
                let trimmed = payload.get().trim_start();
                if trimmed.starts_with('{') {
                    let wire = WireObject::parse(payload.get().as_bytes())?;
                    return Ok(EncodeOutcome {
                        wire,
                        diagnostics: Vec::new(),
                        stats: EngineStats {
                            wire_fields_preserved: 1,
                            ..EngineStats::default()
                        },
                    });
                }
                let mut wire = WireObject::default();
                wire.insert_raw("type".to_owned(), raw_string(kind)?);
                wire.insert_raw("payload".to_owned(), payload.clone());
                return Ok(EncodeOutcome {
                    wire,
                    diagnostics: Vec::new(),
                    stats: EngineStats::default(),
                });
            }
            return Err(ProtocolIrError::Unsupported {
                node: NodeKind::StreamEvent,
                field: kind.to_owned(),
                reason: format!("{protocol} encode adapter has no variant for {kind}"),
            });
        };
        let mut wire = WireObject::default();
        let mut diagnostics = Vec::new();
        let mut stats = EngineStats::default();
        self.encode_stream_variant(protocol, variant, &event.event, &mut wire, &mut diagnostics, &mut stats)?;
        for (key, raw) in event.extensions.into_entries() {
            merge_stream_extension_field(&mut wire, key, raw, &mut stats)?;
        }
        Ok(EncodeOutcome { wire, diagnostics, stats })
    }

    fn stream_match_matches(&self, rule: &StreamMatch, wire: &WireObject) -> Result<bool, ProtocolIrError> {
        match rule {
            StreamMatch::PathEquals { path, value } => {
                let Some(raw) = read_path_raw(wire, &split_stream_path(path)?)? else {
                    return Ok(false);
                };
                Ok(parse_optional_string(&raw).as_deref() == Some(value.as_str()))
            }
            StreamMatch::PathPresent { path } => Ok(read_path_raw(wire, &split_stream_path(path)?)?.is_some_and(|raw| raw.get().trim() != "null")),
            StreamMatch::PathAbsent { path } => Ok(read_path_raw(wire, &split_stream_path(path)?)?.is_none_or(|raw| raw.get().trim() == "null")),
            StreamMatch::AllPresent { paths } => {
                for path in paths {
                    let present = read_path_raw(wire, &split_stream_path(path)?)?.is_some_and(|raw| raw.get().trim() != "null");
                    if !present {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            StreamMatch::All { matches } => {
                for nested in matches {
                    if !self.stream_match_matches(nested, wire)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            StreamMatch::Always => Ok(true),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_stream_variant(
        &self,
        protocol: ProtocolId,
        variant: &StreamEventVariant,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<StreamEvent, ProtocolIrError> {
        let (p, v, w, dg, st) = (protocol, variant, wire, diagnostics, stats);
        let field = v.kind.as_str();
        let missing = |field: &str| ProtocolIrError::MissingRequiredField {
            protocol: p,
            direction: Direction::Decode,
            node: NodeKind::StreamEvent,
            field: field.to_owned(),
        };
        let event = match v.kind.as_str() {
            "response_started" => StreamEvent::ResponseStarted {
                id: take_opt_str(p, w, v.id.as_deref(), "id", st)?,
                model: take_opt_str(p, w, v.model.as_deref(), "model", st)?,
            },
            "content_delta" => StreamEvent::ContentDelta {
                index: take_idx(p, w, v.index.as_deref(), v.default_index.unwrap_or(0), "index", st)?,
                part_index: take_idx(p, w, v.part_index.as_deref(), v.default_part_index.unwrap_or(0), "part_index", st)?,
                delta: take_opt_str(p, w, v.delta.as_deref(), "delta", st)?.unwrap_or_default(),
            },
            "reasoning_delta" => StreamEvent::ReasoningDelta {
                index: take_idx(p, w, v.index.as_deref(), v.default_index.unwrap_or(0), "index", st)?,
                delta: take_opt_str(p, w, v.delta.as_deref(), "delta", st)?.unwrap_or_default(),
            },
            "tool_call_delta" => {
                let arguments_delta = match take_opt_path(w, v.arguments_delta.as_deref(), st)? {
                    Some(raw) if raw.get().trim_start().starts_with('"') => {
                        parse_string(p, Direction::Decode, NodeKind::StreamEvent, "arguments_delta", &raw)?
                    }
                    Some(raw) => raw.get().trim().to_owned(),
                    None => String::new(),
                };
                StreamEvent::ToolCallDelta {
                    index: take_idx(p, w, v.index.as_deref(), v.default_index.unwrap_or(0), "index", st)?,
                    call_id: take_opt_str(p, w, v.call_id.as_deref(), "call_id", st)?,
                    name: take_opt_str(p, w, v.name.as_deref(), "name", st)?,
                    arguments_delta,
                }
            }
            "usage" => {
                let raw = take_opt_path(w, v.usage.as_deref(), st)?.ok_or_else(|| missing("usage"))?;
                let usage_wire: WireObject = serde_json::from_str(raw.get())?;
                StreamEvent::Usage {
                    usage: self.decode_usage_node(p, usage_wire, dg, st)?,
                }
            }
            "response_completed" => {
                let mut response = if let Some(path) = v.response.as_deref() {
                    let raw = take_opt_path(w, Some(path), st)?.ok_or_else(|| missing("response"))?;
                    let outcome = self.decode_response(p, raw.get().as_bytes())?;
                    dg.extend(outcome.diagnostics);
                    merge_engine_stats(st, &outcome.stats);
                    outcome.value
                } else {
                    CanonicalResponse::default()
                };
                if let Some(id) = take_opt_str(p, w, v.id.as_deref(), "id", st)? {
                    response.id = Some(id);
                }
                if let Some(model) = take_opt_str(p, w, v.model.as_deref(), "model", st)? {
                    response.model = Some(model);
                }
                if let Some(raw) = take_opt_path(w, v.finish.as_deref(), st)? {
                    response.finish = Some(FinishReason::from_ir_name(&decode_stream_finish(p, "finish", &raw, &v.finish_values)?));
                }
                if let Some(raw) = take_opt_path(w, v.usage.as_deref(), st)? {
                    let usage_wire: WireObject = serde_json::from_str(raw.get())?;
                    response.usage = Some(self.decode_usage_node(p, usage_wire, dg, st)?);
                }
                StreamEvent::ResponseCompleted { response }
            }
            "error" => {
                let code = take_opt_str(p, w, v.code.as_deref(), "code", st)?;
                let error_type = if v.error_type == v.code {
                    code.clone()
                } else {
                    take_opt_str(p, w, v.error_type.as_deref(), "error_type", st)?
                };
                StreamEvent::Error {
                    code,
                    message: take_opt_str(p, w, v.message.as_deref(), "message", st)?.unwrap_or_default(),
                    error_type,
                }
            }
            "item_added" | "item_done" => {
                let index = take_idx(p, w, v.index.as_deref(), v.default_index.unwrap_or(0), "index", st)?;
                let kind = match &v.item_kind_const {
                    Some(kind) => Some(kind.clone()),
                    None => peek_stream_optional_string(p, w, v.item_kind.as_deref(), "item_kind")?,
                };
                let item = match take_opt_path(w, v.item.as_deref(), st)? {
                    Some(raw) => Some(self.decode_stream_item(p, v, raw, kind, dg, st)?),
                    None => None,
                };
                if v.kind == "item_added" {
                    StreamEvent::ItemAdded {
                        index,
                        item: item.ok_or_else(|| missing("item"))?,
                    }
                } else {
                    StreamEvent::ItemDone { index, item }
                }
            }
            other => {
                return Err(ProtocolIrError::Unsupported {
                    node: NodeKind::StreamEvent,
                    field: other.to_owned(),
                    reason: format!("stream event kind {other} is not implemented"),
                })
            }
        };
        Ok(event).map_err(|error: ProtocolIrError| match error {
            ProtocolIrError::InvalidFieldValue {
                protocol: inner_protocol,
                direction,
                node,
                field: inner_field,
                message,
            } => ProtocolIrError::InvalidFieldValue {
                protocol: inner_protocol,
                direction,
                node,
                field: if inner_field.is_empty() { field.to_owned() } else { inner_field },
                message,
            },
            other => other,
        })
    }

    fn decode_stream_item(
        &self,
        protocol: ProtocolId,
        variant: &StreamEventVariant,
        raw: Box<RawValue>,
        fallback_kind: Option<String>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Item, ProtocolIrError> {
        let mut opaque_kind = fallback_kind;
        let mut target_node = variant.item_node;
        if target_node.is_none() {
            if let Some(path) = variant.item_discriminant.as_deref() {
                let item_wire = WireObject::parse(raw.get().as_bytes())?;
                let discriminant = read_path_raw(&item_wire, &split_stream_path(path)?)?
                    .as_deref()
                    .and_then(parse_optional_string);
                if opaque_kind.is_none() {
                    opaque_kind = discriminant.clone();
                }
                if let Some(value) = discriminant {
                    target_node = variant.item_variants.get(&value).copied();
                }
            }
        }
        let Some(node) = target_node else {
            return Ok(Item::Opaque {
                kind: opaque_kind.unwrap_or_else(|| "opaque".to_owned()),
                payload: raw,
                extensions: Extensions::new(),
            });
        };
        stats.nested_objects_decoded += 1;
        let decode_result = match node {
            NodeKind::Message => {
                let wire = WireObject::parse(raw.get().as_bytes())?;
                self.decode_message_node(protocol, wire, diagnostics, stats).map(Item::Message)
            }
            NodeKind::ToolCall => {
                let wire = WireObject::parse(raw.get().as_bytes())?;
                self.decode_tool_call_node(protocol, wire, diagnostics, stats).map(Item::ToolCall)
            }
            NodeKind::ToolResult => {
                let wire = WireObject::parse(raw.get().as_bytes())?;
                self.decode_tool_result_node(protocol, wire, diagnostics, stats).map(Item::ToolResult)
            }
            NodeKind::Reasoning => {
                let wire = WireObject::parse(raw.get().as_bytes())?;
                self.decode_reasoning_node(protocol, wire, diagnostics, stats).map(Item::Reasoning)
            }
            other => {
                return Err(ProtocolIrError::Schema(format!(
                    "{}: stream item uses unsupported node {}",
                    protocol.as_str(),
                    other.as_str()
                )));
            }
        };
        match decode_result {
            Ok(item) => Ok(item),
            Err(_) => {
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Decode,
                    NodeKind::StreamEvent,
                    "item",
                    DiagnosticKind::UnsupportedField,
                    format!("stream item could not be decoded as {} and is preserved opaquely", node.as_str()),
                ));
                Ok(Item::Opaque {
                    kind: opaque_kind.unwrap_or_else(|| node.as_str().to_owned()),
                    payload: raw,
                    extensions: Extensions::new(),
                })
            }
        }
    }

    fn encode_stream_item(
        &self,
        protocol: ProtocolId,
        item: &Item,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        match item {
            Item::Opaque { payload, .. } => Ok(Some(payload.clone())),
            Item::Message(message) => {
                stats.nested_objects_encoded += 1;
                let wire = self.encode_message_node(protocol, message.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
            Item::ToolCall(call) => {
                stats.nested_objects_encoded += 1;
                let wire = self.encode_tool_call_node(protocol, call.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
            Item::ToolResult(result) => {
                stats.nested_objects_encoded += 1;
                let wire = self.encode_tool_result_node(protocol, result.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
            Item::Reasoning(reasoning) => {
                stats.nested_objects_encoded += 1;
                let wire = self.encode_reasoning_node(protocol, reasoning.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
        }
    }

    fn encode_stream_variant(
        &self,
        protocol: ProtocolId,
        variant: &StreamEventVariant,
        event: &StreamEvent,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let (p, v, w, dg, st) = (protocol, variant, wire, diagnostics, stats);
        if let Some(event_type) = &v.emit_type {
            w.insert_raw("type".to_owned(), raw_string(event_type)?);
            st.wire_fields_emitted += 1;
        }
        for (path, value) in &v.const_fields {
            put_path(w, path, raw_from_serialize(value)?, st)?;
        }
        let index_enabled = |field: &Option<String>| field.is_some();
        match event {
            StreamEvent::ResponseStarted { id, model } => {
                put_str(w, v.id.as_deref(), id.as_deref(), st)?;
                put_str(w, v.model.as_deref(), model.as_deref(), st)?;
            }
            StreamEvent::ContentDelta { index, part_index, delta } => {
                put_idx(w, v.index.as_deref(), *index, index_enabled(&v.index), st)?;
                put_idx(w, v.part_index.as_deref(), *part_index, index_enabled(&v.part_index), st)?;
                put_str(w, v.delta.as_deref(), Some(delta.as_str()), st)?;
            }
            StreamEvent::ReasoningDelta { index, delta } => {
                put_idx(w, v.index.as_deref(), *index, index_enabled(&v.index), st)?;
                put_str(w, v.delta.as_deref(), Some(delta.as_str()), st)?;
            }
            StreamEvent::ToolCallDelta {
                index,
                call_id,
                name,
                arguments_delta,
            } => {
                put_idx(w, v.index.as_deref(), *index, index_enabled(&v.index), st)?;
                put_str(w, v.call_id.as_deref(), call_id.as_deref(), st)?;
                put_str(w, v.name.as_deref(), name.as_deref(), st)?;
                if let Some(path) = v.arguments_delta.as_deref() {
                    let trimmed = arguments_delta.trim();
                    let raw = match serde_json::from_str::<Box<RawValue>>(trimmed)
                        .ok()
                        .filter(|_| v.arguments_delta_json && (trimmed.starts_with('{') || trimmed.starts_with('[')))
                    {
                        Some(raw) => raw,
                        None => raw_string(arguments_delta)?,
                    };
                    put_path(w, path, raw, st)?;
                }
            }
            StreamEvent::Usage { usage } => {
                let path = v.usage.as_deref().ok_or_else(|| ProtocolIrError::Unsupported {
                    node: NodeKind::StreamEvent,
                    field: "usage".to_owned(),
                    reason: format!("{p} encode variant for usage has no wire path"),
                })?;
                let usage_wire = self.encode_usage_node(p, usage.clone(), st)?;
                put_path(w, path, raw_from_serialize(&usage_wire)?, st)?;
            }
            StreamEvent::ResponseCompleted { response } => {
                if let Some(path) = v.response.as_deref() {
                    let outcome = self.encode_response(p, response.clone())?;
                    dg.extend(outcome.diagnostics);
                    merge_engine_stats(st, &outcome.stats);
                    put_path(w, path, raw_from_serialize(&outcome.wire)?, st)?;
                } else {
                    put_str(w, v.id.as_deref(), response.id.as_deref(), st)?;
                    put_str(w, v.model.as_deref(), response.model.as_deref(), st)?;
                    if let (Some(path), Some(finish)) = (v.finish.as_deref(), response.finish.as_ref()) {
                        let wire_finish = encode_stream_finish(p, finish.as_ir_name(), &v.finish_values)?;
                        put_path(w, path, raw_string(&wire_finish)?, st)?;
                    }
                    if let (Some(path), Some(usage)) = (v.usage.as_deref(), response.usage.clone()) {
                        let usage_wire = self.encode_usage_node(p, usage, st)?;
                        put_path(w, path, raw_from_serialize(&usage_wire)?, st)?;
                    }
                }
            }
            StreamEvent::Error { code, message, error_type } => {
                put_str(w, v.code.as_deref(), code.as_deref(), st)?;
                put_str(w, v.message.as_deref(), Some(message.as_str()), st)?;
                put_str(w, v.error_type.as_deref(), error_type.as_deref(), st)?;
            }
            StreamEvent::ItemAdded { index, item } => {
                put_idx(w, v.index.as_deref(), *index, index_enabled(&v.index), st)?;
                if let Some(path) = v.item.as_deref() {
                    if let Some(raw) = self.encode_stream_item(p, item, dg, st)? {
                        put_path(w, path, raw, st)?;
                    }
                }
            }
            StreamEvent::ItemDone { index, item } => {
                put_idx(w, v.index.as_deref(), *index, index_enabled(&v.index), st)?;
                if let (Some(path), Some(item)) = (v.item.as_deref(), item) {
                    if let Some(raw) = self.encode_stream_item(p, item, dg, st)? {
                        put_path(w, path, raw, st)?;
                    }
                }
            }
            StreamEvent::Extension { kind, payload } => {
                w.insert_raw("type".to_owned(), raw_string(v.emit_type.as_deref().unwrap_or(kind.as_str()))?);
                w.insert_raw("payload".to_owned(), payload.clone());
            }
        }
        collect_unmapped_stream_diagnostics(p, v, event, dg);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_request_rule(
        &self,
        p: ProtocolId,
        rl: &FieldRule,
        value: &mut CanonicalRequest,
        wire: &mut WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        self.decode_root_rule(p, rl, &mut RootDecode::Request(value), wire, dg, st)
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_response_rule(
        &self,
        p: ProtocolId,
        rl: &FieldRule,
        value: &mut CanonicalResponse,
        wire: &mut WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        self.decode_root_rule(p, rl, &mut RootDecode::Response(value), wire, dg, st)
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_root_rule(
        &self,
        p: ProtocolId,
        rl: &FieldRule,
        target: &mut RootDecode<'_>,
        wire: &mut WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let dir = Direction::Decode;
        let node = target.node();
        match &rl.op {
            RuleOp::Direct { wire: wk } => {
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    root_decode_apply!(self, target, p, &rl.field, raw, dg, st)?;
                }
            }
            RuleOp::Enum { wire: wk, values, .. } => {
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    let mapped = map_enum_decode(p, dir, node, &rl.field, &raw, values)?;
                    target.mark_status_present(&rl.field);
                    root_decode_apply!(self, target, p, &rl.field, raw_string(&mapped)?, dg, st)?;
                }
            }
            RuleOp::Const { value: constant } => {
                let raw = serde_json::value::to_raw_value(constant)?;
                root_decode_apply!(self, target, p, &rl.field, raw, dg, st)?;
            }
            RuleOp::Nested { wire: wk, node: nested } => {
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    root_decode_nested!(self, target, p, &rl.field, *nested, &raw, dg, st)?;
                }
            }
            RuleOp::List { wire: wk, node: nested } => {
                let RootDecode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    match (rl.field.as_str(), *nested) {
                        ("tools", NodeKind::ToolDeclaration) => value.tools = self.decode_tool_list(p, &raw, dg, st)?,
                        (field, nested) => {
                            return Err(invalid_field(
                                p,
                                dir,
                                node,
                                field,
                                format!("request list decoder for node {} is not implemented", nested.as_str()),
                            ))
                        }
                    }
                }
            }
            RuleOp::NestedList {
                wire: wk,
                inner_wire,
                node: nested,
            } => {
                let RootDecode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    if rl.field != "tools" || *nested != NodeKind::ToolDeclaration {
                        return Err(invalid_field(p, dir, node, &rl.field, "nested list decoder only supports tools"));
                    }
                    value.tools = self.decode_nested_tool_list(p, &raw, inner_wire, dg, st)?;
                }
            }
            RuleOp::ItemList {
                wire: wk,
                discriminant: dc,
                variants,
                default_node: dn,
            } => {
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    if rl.field != "items" {
                        return Err(invalid_field(
                            p,
                            dir,
                            node,
                            &rl.field,
                            format!("item list decoder is only supported for {} items", target.kind()),
                        ));
                    }
                    let items = self.decode_item_list(p, &raw, dc, variants, *dn, dg, st)?;
                    target.assign_items(items, node == NodeKind::Response);
                }
            }
            RuleOp::Flatten {
                wire: wire_keys,
                node: nested,
            } => {
                let RootDecode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                self.decode_spread_sampling(p, rl, wire, value, dg, st, wire_keys, *nested)?;
            }
            RuleOp::StringMap { wire: wk } => {
                let RootDecode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    value.metadata = self.decode_string_map(&raw)?;
                }
            }
            RuleOp::ItemStream {
                wire: wk,
                item_field,
                discriminant: dc,
                variants,
                default_node: dn,
                ..
            } => {
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    if rl.field != "items" {
                        return Err(invalid_field(
                            p,
                            dir,
                            node,
                            &rl.field,
                            format!("item stream decoder is only supported for {} items", target.kind()),
                        ));
                    }
                    let items = self.decode_item_stream(p, &raw, item_field.as_deref(), dc, variants, *dn, dg, st)?;
                    target.assign_items(items, false);
                }
            }
            RuleOp::ItemStreams { sources } => {
                if rl.field != "items" {
                    return Err(invalid_field(
                        p,
                        dir,
                        node,
                        &rl.field,
                        format!("item streams decoder is only supported for {} items", target.kind()),
                    ));
                }
                let mut combined = Vec::new();
                for source in sources {
                    if let Some(raw) = wire.take(&source.wire) {
                        st.wire_fields_consumed += 1;
                        combined.extend(self.decode_item_stream_source(p, source, &raw, dg, st)?);
                    }
                }
                if combined.is_empty() && rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
                target.extend_items(combined);
            }
            RuleOp::Path { path } => {
                if let Some(raw) = take_path(wire, path, st)? {
                    root_decode_apply!(self, target, p, &rl.field, raw, dg, st)?;
                }
            }
            RuleOp::PeekPath { path } => {
                if let Some(raw) = read_path_raw(wire, path)? {
                    root_decode_apply!(self, target, p, &rl.field, raw, dg, st)?;
                }
            }
            RuleOp::EnumPath { path, values } => {
                let RootDecode::Response(_) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(raw) = read_path_raw(wire, path)? {
                    let mapped = map_enum_decode(p, dir, node, &rl.field, &raw, values)?;
                    root_decode_apply!(self, target, p, &rl.field, raw_string(&mapped)?, dg, st)?;
                }
            }
            RuleOp::ToolChoice { wire: wk, shape } => {
                let RootDecode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(raw) = take_required(wire, wk, rl, p, dir, node, st)? {
                    value.tool_choice = Some(decode_tool_choice_wire(p, *shape, raw, dg, st)?);
                }
            }
            RuleOp::ResponseFormat { shape } => {
                let RootDecode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                let raw = match shape {
                    ResponseFormatShape::OpenaiChat => take_required(wire, "response_format", rl, p, dir, node, st)?,
                    ResponseFormatShape::Responses => take_path(wire, &["text".to_owned(), "format".to_owned()], st)?,
                    ResponseFormatShape::Gemini => take_gemini_response_format_wire(&mut value.sampling.extensions, st)?,
                };
                if let Some(raw) = raw {
                    value.response_format = Some(decode_response_format_wire(p, *shape, raw, st)?);
                }
            }
            RuleOp::Reasoning { shape } => {
                let RootDecode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                let decoded = match shape {
                    ReasoningShape::OpenaiChat => take_required(wire, "reasoning_effort", rl, p, dir, node, st)?
                        .map(|raw| decode_chat_reasoning_wire(p, raw))
                        .transpose()?,
                    ReasoningShape::Responses => take_required(wire, "reasoning", rl, p, dir, node, st)?
                        .map(|raw| decode_responses_reasoning_wire(p, &raw, st))
                        .transpose()?,
                    ReasoningShape::Anthropic => {
                        let thinking = wire.take("thinking");
                        if thinking.is_some() {
                            st.wire_fields_consumed += 1;
                        }
                        let effort = take_path(wire, &["output_config".to_owned(), "effort".to_owned()], st)?;
                        if thinking.is_none() && effort.is_none() {
                            None
                        } else {
                            Some(decode_anthropic_reasoning_wire(p, thinking, effort, st)?)
                        }
                    }
                    ReasoningShape::Gemini => take_gemini_reasoning_wire(&mut value.sampling.extensions, st)?
                        .map(|raw| decode_gemini_reasoning_wire(p, &raw, st))
                        .transpose()?,
                };
                if let Some(reasoning) = decoded {
                    value.reasoning = Some(reasoning);
                }
            }
            RuleOp::Hook { hook_id, wire: wire_keys } => {
                let mut inputs = Vec::new();
                for wk in wire_keys {
                    if let Some(raw) = wire.take(wk) {
                        st.wire_fields_consumed += 1;
                        inputs.push((wk.clone(), raw));
                    }
                }
                if inputs.is_empty() && rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
                let output = self.run_decode_hook(p, dir, node, rl, hook_id, inputs)?;
                st.hooks_called += 1;
                root_decode_apply!(self, target, p, &rl.field, output, dg, st)?;
            }
            RuleOp::Unsupported { reason, wire: maybe_wire } => {
                if let Some(wk) = maybe_wire {
                    if let Some(raw) = wire.take(wk) {
                        st.wire_fields_consumed += 1;
                        match target {
                            RootDecode::Request(v) => v.extensions.insert_raw(wk.clone(), raw),
                            RootDecode::Response(v) => v.extensions.insert_raw(wk.clone(), raw),
                        }
                        push_diagnostic(dg, p, dir, node, &rl.field, DiagnosticKind::UnsupportedField, reason);
                    }
                }
            }
            _ => return Err(target.invalid_op(p, dir, rl)),
        }
        Ok(())
    }

    fn run_decode_hook(
        &self,
        p: ProtocolId,
        dir: Direction,
        node: NodeKind,
        rl: &FieldRule,
        hook_id: &str,
        inputs: Vec<(String, Box<RawValue>)>,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
        let hook = self.hooks.get(hook_id).ok_or_else(|| ProtocolIrError::UnknownHook {
            table_id: format!("{}:runtime", p.as_str()),
            direction: dir,
            node,
            field: rl.field.clone(),
            hook_id: hook_id.to_owned(),
        })?;
        hook.decode(inputs).map_err(|message| ProtocolIrError::HookFailed {
            hook_id: hook_id.to_owned(),
            direction: dir,
            node,
            field: rl.field.clone(),
            message,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_request_rule(
        &self,
        p: ProtocolId,
        rl: &FieldRule,
        request: &mut CanonicalRequest,
        wire: &mut WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        self.encode_root_rule(p, rl, &mut RootEncode::Request(request), wire, dg, st)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_response_rule(
        &self,
        p: ProtocolId,
        rl: &FieldRule,
        response: &mut CanonicalResponse,
        wire: &mut WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        self.encode_root_rule(p, rl, &mut RootEncode::Response(response), wire, dg, st)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_root_rule(
        &self,
        p: ProtocolId,
        rl: &FieldRule,
        target: &mut RootEncode<'_>,
        wire: &mut WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let dir = Direction::Encode;
        let node = target.node();
        match &rl.op {
            RuleOp::Direct { wire: wk } => {
                if let Some(raw) = target.value(p, &rl.field)? {
                    wire.insert_raw(wk.clone(), raw);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::Enum { wire: wk, values, .. } => {
                if !target.enum_emit(&rl.field) {
                    return Ok(());
                }
                if let Some(raw) = target.value(p, &rl.field)? {
                    let wire_value = map_enum_encode(p, dir, node, &rl.field, &raw, values)?;
                    wire.insert_raw(wk.clone(), raw_string(&wire_value)?);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::Const { .. } => {}
            RuleOp::Nested { wire: wk, node: nested } => {
                if let Some(raw) = root_encode_nested!(self, target, p, &rl.field, *nested, dg, st)? {
                    wire.insert_raw(wk.clone(), raw);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::List { wire: wk, node: nested } => {
                let RootEncode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if *nested != NodeKind::ToolDeclaration || rl.field != "tools" {
                    return Err(invalid_field(
                        p,
                        dir,
                        node,
                        &rl.field,
                        format!("request list encoder for node {} is not implemented", nested.as_str()),
                    ));
                }
                if !value.tools.is_empty() {
                    let tools = std::mem::take(&mut value.tools);
                    wire.insert_raw(wk.clone(), self.encode_tool_list(p, tools, dg, st)?);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::NestedList {
                wire: wk,
                inner_wire,
                node: nested,
            } => {
                let RootEncode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if rl.field != "tools" || *nested != NodeKind::ToolDeclaration {
                    return Err(invalid_field(p, dir, node, &rl.field, "nested list encoder only supports tools"));
                }
                if !value.tools.is_empty() {
                    let tools = std::mem::take(&mut value.tools);
                    wire.insert_raw(wk.clone(), self.encode_nested_tool_list(p, tools, inner_wire, dg, st)?);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::ItemList {
                wire: wk,
                discriminant: dc,
                variants,
                ..
            } => {
                if rl.field != "items" {
                    return Err(invalid_field(
                        p,
                        dir,
                        node,
                        &rl.field,
                        format!("item list encoder is only supported for {} items", target.kind()),
                    ));
                }
                if target.has_items() {
                    let raw = self.encode_item_list(p, target.take_items(), dc, variants, dg, st)?;
                    wire.insert_raw(wk.clone(), raw);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::Flatten {
                wire: wire_keys,
                node: nested,
            } => {
                let RootEncode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if *nested != NodeKind::Sampling {
                    return Err(invalid_field(
                        p,
                        dir,
                        node,
                        &rl.field,
                        format!("request flatten encoder for node {} is not implemented", nested.as_str()),
                    ));
                }
                let sampling = std::mem::take(&mut value.sampling);
                self.encode_spread_sampling(p, sampling, wire, dg, st, wire_keys)?;
            }
            RuleOp::StringMap { wire: wk } => {
                let RootEncode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if !value.metadata.is_empty() {
                    let metadata = std::mem::take(&mut value.metadata);
                    wire.insert_raw(wk.clone(), self.encode_string_map(metadata)?);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::ItemStream {
                wire: wk,
                item_field,
                index_field,
                discriminant: dc,
                variants,
                ..
            } => {
                if rl.field != "items" {
                    return Err(invalid_field(
                        p,
                        dir,
                        node,
                        &rl.field,
                        format!("item stream encoder is only supported for {} items", target.kind()),
                    ));
                }
                if target.has_items() {
                    let raw = self.encode_item_stream(
                        p,
                        target.take_items(),
                        item_field.as_deref(),
                        index_field.as_deref(),
                        dc,
                        variants,
                        dg,
                        st,
                    )?;
                    wire.insert_raw(wk.clone(), raw);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::ItemStreams { sources } => {
                if rl.field != "items" {
                    return Err(invalid_field(
                        p,
                        dir,
                        node,
                        &rl.field,
                        format!("item streams encoder is only supported for {} items", target.kind()),
                    ));
                }
                let mut items = target.take_items();
                let mut emitted = 0usize;
                for source in sources {
                    if let Some(role) = source.text_message_role.as_deref() {
                        if let Some(raw) = self.encode_text_message_source(p, role, source.text_object_wire.as_deref(), &mut items, dg, st)? {
                            wire.insert_raw(source.wire.clone(), raw);
                            emitted += 1;
                            st.wire_fields_emitted += 1;
                        }
                    } else if !items.is_empty() {
                        let dc = source.discriminant.as_deref().unwrap_or_default();
                        let raw = self.encode_item_stream(
                            p,
                            std::mem::take(&mut items),
                            source.item_field.as_deref(),
                            source.index_field.as_deref(),
                            dc,
                            &source.variants,
                            dg,
                            st,
                        )?;
                        wire.insert_raw(source.wire.clone(), raw);
                        emitted += 1;
                        st.wire_fields_emitted += 1;
                    }
                }
                if !items.is_empty() {
                    return Err(invalid_field(p, dir, node, &rl.field, "item streams encoder left unconsumed items"));
                }
                if emitted == 0 && rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::Path { path } => {
                if let Some(raw) = target.value(p, &rl.field)? {
                    insert_path_raw(wire, path, raw)?;
                    st.wire_fields_emitted += 1;
                }
            }
            RuleOp::PeekPath { path } => {
                if let Some(raw) = target.value(p, &rl.field)? {
                    insert_path_raw(wire, path, raw)?;
                    st.wire_fields_emitted += 1;
                }
            }
            RuleOp::EnumPath { path, values } => {
                let RootEncode::Response(_) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(raw) = target.value(p, &rl.field)? {
                    let wire_value = map_enum_encode(p, dir, node, &rl.field, &raw, values)?;
                    insert_path_raw(wire, path, raw_string(&wire_value)?)?;
                    st.wire_fields_emitted += 1;
                }
            }
            RuleOp::ToolChoice { wire: wk, shape } => {
                let RootEncode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(choice) = value.tool_choice.take() {
                    let raw = encode_tool_choice_wire(p, *shape, choice, dg, st)?;
                    wire.insert_raw(wk.clone(), raw);
                    st.wire_fields_emitted += 1;
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::ResponseFormat { shape } => {
                let RootEncode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(format) = value.response_format.take() {
                    if encode_response_format_into(p, *shape, format, wire, dg, st)? {
                        st.wire_fields_emitted += 1;
                    }
                }
            }
            RuleOp::Reasoning { shape } => {
                let RootEncode::Request(value) = target else {
                    return Err(target.invalid_op(p, dir, rl));
                };
                if let Some(reasoning) = value.reasoning.take() {
                    let wrote = match *shape {
                        ReasoningShape::Responses => encode_responses_reasoning(p, reasoning, dg, wire, st)?,
                        ReasoningShape::OpenaiChat => encode_chat_reasoning(p, reasoning, dg, wire)?,
                        ReasoningShape::Anthropic => encode_anthropic_reasoning(p, reasoning, dg, wire, st)?,
                        ReasoningShape::Gemini => encode_gemini_reasoning(p, reasoning, dg, wire, st)?,
                    };
                    if wrote {
                        st.wire_fields_emitted += 1;
                    }
                }
            }
            RuleOp::Hook { hook_id, wire: wire_keys } => {
                if let Some(raw) = target.value(p, &rl.field)? {
                    let hook = self.hooks.get(hook_id).ok_or_else(|| ProtocolIrError::UnknownHook {
                        table_id: format!("{}:runtime", p.as_str()),
                        direction: dir,
                        node,
                        field: rl.field.clone(),
                        hook_id: hook_id.clone(),
                    })?;
                    let outputs = hook.encode(raw).map_err(|message| ProtocolIrError::HookFailed {
                        hook_id: hook_id.clone(),
                        direction: dir,
                        node,
                        field: rl.field.clone(),
                        message,
                    })?;
                    st.hooks_called += 1;
                    for (key, value) in outputs {
                        if wire_keys.iter().any(|allowed| allowed == &key) {
                            wire.insert_raw(key, value);
                            st.wire_fields_emitted += 1;
                        }
                    }
                } else if rl.required {
                    return Err(missing_required(p, dir, node, rl));
                }
            }
            RuleOp::Unsupported { reason, .. } => {
                if target.field_present(&rl.field) {
                    push_diagnostic(dg, p, dir, node, &rl.field, DiagnosticKind::DroppedOnEncode, reason);
                }
            }
            _ => return Err(target.invalid_op(p, dir, rl)),
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn decode_request_nested(
        &self,
        p: ProtocolId,
        field: &str,
        node: NodeKind,
        raw: &RawValue,
        value: &mut CanonicalRequest,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        st.nested_objects_decoded += 1;
        let wire: WireObject = serde_json::from_str(raw.get())?;
        match (field, node) {
            ("sampling", NodeKind::Sampling) => {
                value.sampling = self.decode_sampling_node(p, wire, dg, st)?;
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol: p,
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
        p: ProtocolId,
        field: &str,
        node: NodeKind,
        raw: &RawValue,
        value: &mut CanonicalResponse,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        st.nested_objects_decoded += 1;
        let wire: WireObject = serde_json::from_str(raw.get())?;
        match (field, node) {
            ("usage", NodeKind::Usage) => {
                value.usage = Some(self.decode_usage_node(p, wire, dg, st)?);
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol: p,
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
        p: ProtocolId,
        mut wire: WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<Sampling, ProtocolIrError> {
        let rules = self.registry.node_rules(p, Direction::Decode, NodeKind::Sampling)?;
        let mut value = Sampling::default();
        for rl in &rules.rules {
            if !self.predicate_matches(p, rl, &wire)? {
                continue;
            }
            match &rl.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = take_required(&mut wire, key, rl, p, Direction::Decode, NodeKind::Sampling, st)? {
                        apply_scalar_value(p, &rl.field, raw, ScalarTarget::Sampling(&mut value))?;
                    }
                }
                RuleOp::Unsupported { reason, wire: Some(key) } => {
                    if let Some(raw) = wire.take(key) {
                        st.wire_fields_consumed += 1;
                        value.extensions.insert_raw(key.clone(), raw);
                        dg.push(ConversionDiagnostic::new(
                            p,
                            Direction::Decode,
                            NodeKind::Sampling,
                            &rl.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                _ => {}
            }
        }
        merge_remaining_extensions(&mut value.extensions, wire, st);
        Ok(value)
    }

    fn decode_usage_node(
        &self,
        p: ProtocolId,
        mut wire: WireObject,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<Usage, ProtocolIrError> {
        let rules = self.registry.node_rules(p, Direction::Decode, NodeKind::Usage)?;
        let mut value = Usage::default();
        for rl in &rules.rules {
            if !self.predicate_matches(p, rl, &wire)? {
                continue;
            }
            match &rl.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = take_required(&mut wire, key, rl, p, Direction::Decode, NodeKind::Usage, st)? {
                        apply_scalar_value(p, &rl.field, raw, ScalarTarget::Usage(&mut value))?;
                    }
                }
                RuleOp::Unsupported { reason, wire: Some(key) } => {
                    if let Some(raw) = wire.take(key) {
                        st.wire_fields_consumed += 1;
                        value.extensions.insert_raw(key.clone(), raw);
                        dg.push(ConversionDiagnostic::new(
                            p,
                            Direction::Decode,
                            NodeKind::Usage,
                            &rl.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                _ => {}
            }
        }
        merge_remaining_extensions(&mut value.extensions, wire, st);
        Ok(value)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_request_value(
        &self,
        p: ProtocolId,
        field: &str,
        raw: Box<RawValue>,
        value: &mut CanonicalRequest,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        match field {
            "model" => value.model = Some(parse_string(p, Direction::Decode, NodeKind::Request, field, &raw)?),
            "stream" => value.stream = Some(parse_bool(p, Direction::Decode, NodeKind::Request, field, &raw)?),
            "sampling" => {
                let nested: WireObject = serde_json::from_str(raw.get())?;
                st.nested_objects_decoded += 1;
                value.sampling = self.decode_sampling_node(p, nested, dg, st)?;
            }
            "reasoning" => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol: p,
                    direction: Direction::Decode,
                    node: NodeKind::Request,
                    field: field.to_owned(),
                    message: "reasoning fields must use the reasoning table op".to_owned(),
                });
            }
            "response_format" => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol: p,
                    direction: Direction::Decode,
                    node: NodeKind::Request,
                    field: field.to_owned(),
                    message: "response_format typed decoder is not implemented in phase 1".to_owned(),
                });
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol: p,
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
        p: ProtocolId,
        field: &str,
        raw: Box<RawValue>,
        value: &mut CanonicalResponse,
        dg: &mut Vec<ConversionDiagnostic>,
        st: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        match field {
            "id" => value.id = Some(parse_string(p, Direction::Decode, NodeKind::Response, field, &raw)?),
            "model" => value.model = Some(parse_string(p, Direction::Decode, NodeKind::Response, field, &raw)?),
            "status" => {
                let name = parse_string(p, Direction::Decode, NodeKind::Response, field, &raw)?;
                value.status = ResponseStatus::from_ir_name(&name);
            }
            "finish" => {
                let name = parse_string(p, Direction::Decode, NodeKind::Response, field, &raw)?;
                value.finish = Some(FinishReason::from_ir_name(&name));
            }
            "usage" => {
                let nested: WireObject = serde_json::from_str(raw.get())?;
                st.nested_objects_decoded += 1;
                value.usage = Some(self.decode_usage_node(p, nested, dg, st)?);
            }
            _ => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol: p,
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

    fn encode_sampling_node(&self, protocol: ProtocolId, sampling: Sampling, stats: &mut EngineStats) -> Result<WireObject, ProtocolIrError> {
        let rules = self.registry.node_rules(protocol, Direction::Encode, NodeKind::Sampling)?;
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

    fn encode_usage_node(&self, protocol: ProtocolId, usage: Usage, stats: &mut EngineStats) -> Result<WireObject, ProtocolIrError> {
        let rules = self.registry.node_rules(protocol, Direction::Encode, NodeKind::Usage)?;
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

    fn decode_item_list(
        &self,
        protocol: ProtocolId,
        raw: &RawValue,
        discriminant: &str,
        variants: &std::collections::BTreeMap<String, NodeKind>,
        default_node: Option<NodeKind>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Vec<Item>, ProtocolIrError> {
        let trimmed = raw.get().trim_start();
        if trimmed.starts_with('"') {
            let content: String = serde_json::from_str(raw.get())?;
            return Ok(vec![Item::Message(Message {
                role: Role::User,
                content: vec![ContentPart {
                    kind: ContentPartKind::Text,
                    text: Some(content),
                    ..ContentPart::default()
                }],
                ..Message::default()
            })]);
        }
        let elements: Vec<Box<RawValue>> = serde_json::from_str(raw.get())?;
        let mut items = Vec::with_capacity(elements.len());
        for element in elements {
            let wire = WireObject::parse(element.get().as_bytes())?;
            let discriminant_value = wire.get(discriminant).and_then(|value| parse_optional_string(value));
            let concrete_node = match &discriminant_value {
                Some(kind) => match variants.get(kind) {
                    Some(node) => Some(*node),
                    None => {
                        items.push(Item::Opaque {
                            kind: kind.clone(),
                            payload: element,
                            extensions: Extensions::default(),
                        });
                        continue;
                    }
                },
                None => default_node,
            };
            let Some(node) = concrete_node else {
                items.push(Item::Opaque {
                    kind: String::new(),
                    payload: element,
                    extensions: Extensions::default(),
                });
                continue;
            };
            let item = match node {
                NodeKind::Message => Item::Message(self.decode_message_node(protocol, wire, diagnostics, stats)?),
                NodeKind::ToolCall => Item::ToolCall(self.decode_tool_call_node(protocol, wire, diagnostics, stats)?),
                NodeKind::ToolResult => Item::ToolResult(self.decode_tool_result_node(protocol, wire, diagnostics, stats)?),
                NodeKind::Reasoning => Item::Reasoning(self.decode_reasoning_node(protocol, wire, diagnostics, stats)?),
                other => {
                    return Err(ProtocolIrError::Schema(format!(
                        "{}: item list variant uses unsupported node {}",
                        protocol.as_str(),
                        other.as_str()
                    )));
                }
            };
            items.push(item);
        }
        Ok(items)
    }

    fn decode_tool_list(
        &self,
        protocol: ProtocolId,
        raw: &RawValue,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Vec<ToolDeclaration>, ProtocolIrError> {
        let elements: Vec<Box<RawValue>> = serde_json::from_str(raw.get())?;
        let mut tools = Vec::with_capacity(elements.len());
        for element in elements {
            let wire = WireObject::parse(element.get().as_bytes())?;
            tools.push(self.decode_tool_declaration_node(protocol, wire, diagnostics, stats)?);
        }
        Ok(tools)
    }

    fn decode_nested_tool_list(
        &self,
        protocol: ProtocolId,
        raw: &RawValue,
        inner_wire: &str,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Vec<ToolDeclaration>, ProtocolIrError> {
        let elements: Vec<Box<RawValue>> = serde_json::from_str(raw.get())?;
        let mut tools = Vec::new();
        for element in elements {
            let mut wrapper = WireObject::parse(element.get().as_bytes())?;
            let Some(inner_raw) = wrapper.take(inner_wire) else {
                tools.push(self.decode_tool_declaration_node(protocol, wrapper, diagnostics, stats)?);
                continue;
            };
            let group_extensions = Extensions::from_entries(wrapper.into_extensions().into_entries());
            let inner_elements: Vec<Box<RawValue>> = serde_json::from_str(inner_raw.get())?;
            for inner in inner_elements {
                let inner_wire = WireObject::parse(inner.get().as_bytes())?;
                let mut declaration = self.decode_tool_declaration_node(protocol, inner_wire, diagnostics, stats)?;
                declaration.grouped = true;
                declaration.group_extensions = group_extensions.clone();
                tools.push(declaration);
            }
        }
        Ok(tools)
    }

    fn decode_content_value(
        &self,
        protocol: ProtocolId,
        raw: &RawValue,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Vec<ContentPart>, ProtocolIrError> {
        let trimmed = raw.get().trim_start();
        if trimmed.starts_with('"') {
            let text: String = serde_json::from_str(raw.get())?;
            return Ok(vec![ContentPart {
                kind: ContentPartKind::Text,
                text: Some(text),
                ..ContentPart::default()
            }]);
        }
        if trimmed.starts_with("null") {
            return Ok(Vec::new());
        }
        let elements: Vec<Box<RawValue>> = serde_json::from_str(raw.get())?;
        let mut parts = Vec::with_capacity(elements.len());
        for element in elements {
            let wire = WireObject::parse(element.get().as_bytes())?;
            parts.push(self.decode_content_part_node(protocol, wire, diagnostics, stats)?);
        }
        Ok(parts)
    }

    fn decode_text_list(
        &self,
        protocol: ProtocolId,
        raw: &RawValue,
        text_key: &str,
        diagnostics: &mut Vec<ConversionDiagnostic>,
    ) -> Result<Vec<String>, ProtocolIrError> {
        let elements: Vec<Box<RawValue>> = serde_json::from_str(raw.get())?;
        let mut texts = Vec::with_capacity(elements.len());
        for element in elements {
            let trimmed = element.get().trim_start();
            if trimmed.starts_with('"') {
                texts.push(serde_json::from_str::<String>(element.get())?);
                continue;
            }
            let mut wire = WireObject::parse(element.get().as_bytes())?;
            let text = wire
                .take(text_key)
                .ok_or_else(|| ProtocolIrError::Schema(format!("{}: text list item missing {text_key}", protocol.as_str())))?;
            texts.push(parse_string(protocol, Direction::Decode, NodeKind::Reasoning, text_key, &text)?);
            if wire.contains_key("type") {
                wire.take("type");
            }
            if !wire.is_empty() {
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Decode,
                    NodeKind::Reasoning,
                    text_key,
                    DiagnosticKind::UnsupportedField,
                    "additional text list item fields are not represented in Reasoning IR",
                ));
            }
        }
        Ok(texts)
    }

    fn decode_string_map(&self, raw: &RawValue) -> Result<Vec<(String, String)>, ProtocolIrError> {
        let wire = WireObject::parse(raw.get().as_bytes())?;
        let mut entries = Vec::with_capacity(wire.len());
        for (key, value) in wire.iter() {
            let string = serde_json::from_str::<String>(value.get())?;
            entries.push((key.to_owned(), string));
        }
        Ok(entries)
    }

    fn decode_spread_sampling(
        &self,
        protocol: ProtocolId,
        rule: &FieldRule,
        wire: &mut WireObject,
        value: &mut CanonicalRequest,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
        wire_keys: &[String],
        nested_node: NodeKind,
    ) -> Result<(), ProtocolIrError> {
        if nested_node != NodeKind::Sampling {
            return Err(ProtocolIrError::InvalidFieldValue {
                protocol,
                direction: Direction::Decode,
                node: NodeKind::Request,
                field: rule.field.clone(),
                message: format!("flatten node {} is not supported", nested_node.as_str()),
            });
        }
        let mut nested = WireObject::default();
        for key in wire_keys {
            if let Some(raw) = wire.take(key) {
                stats.wire_fields_consumed += 1;
                nested.insert_raw(key.clone(), raw);
            }
        }
        if nested.is_empty() {
            if rule.required {
                return Err(missing_required(protocol, Direction::Decode, NodeKind::Request, rule));
            }
            return Ok(());
        }
        stats.nested_objects_decoded += 1;
        value.sampling = self.decode_sampling_node(protocol, nested, diagnostics, stats)?;
        Ok(())
    }

    fn encode_tool_list(
        &self,
        protocol: ProtocolId,
        tools: Vec<ToolDeclaration>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
        let mut encoded = Vec::with_capacity(tools.len());
        for tool in tools {
            let wire = self.encode_tool_declaration_node(protocol, tool, diagnostics, stats)?;
            encoded.push(raw_from_serialize(&wire)?);
        }
        raw_from_serialize(&encoded)
    }

    fn encode_nested_tool_list(
        &self,
        protocol: ProtocolId,
        tools: Vec<ToolDeclaration>,
        inner_wire: &str,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
        let mut queue: std::collections::VecDeque<ToolDeclaration> = tools.into();
        let mut encoded = Vec::new();
        while let Some(tool) = queue.pop_front() {
            if !tool.grouped {
                let wire = self.encode_tool_declaration_node(protocol, tool, diagnostics, stats)?;
                encoded.push(raw_from_serialize(&wire)?);
                continue;
            }
            let group_extensions = tool.group_extensions.clone();
            let mut declarations = Vec::new();
            let first = self.encode_tool_declaration_node(protocol, tool, diagnostics, stats)?;
            declarations.push(raw_from_serialize(&first)?);
            while queue
                .front()
                .is_some_and(|next| next.grouped && next.group_extensions == group_extensions)
            {
                let next = queue.pop_front().expect("front checked");
                let wire = self.encode_tool_declaration_node(protocol, next, diagnostics, stats)?;
                declarations.push(raw_from_serialize(&wire)?);
            }
            let mut wrapper = WireObject::default();
            for (key, raw) in group_extensions.into_entries() {
                wrapper.insert_raw(key, raw);
                stats.wire_fields_preserved += 1;
            }
            wrapper.insert_raw(inner_wire.to_owned(), raw_from_serialize(&declarations)?);
            encoded.push(raw_from_serialize(&wrapper)?);
        }
        raw_from_serialize(&encoded)
    }

    fn encode_item_list(
        &self,
        protocol: ProtocolId,
        items: Vec<Item>,
        discriminant: &str,
        variants: &std::collections::BTreeMap<String, NodeKind>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
        let mut encoded = Vec::with_capacity(items.len());
        for item in items {
            let wire = match item {
                Item::Message(message) => {
                    let mut wire = self.encode_message_node(protocol, message, diagnostics, stats)?;
                    if !wire.contains_key(discriminant) {
                        let wire_type = variants
                            .iter()
                            .find_map(|(kind, node)| (*node == NodeKind::Message).then(|| kind.clone()))
                            .unwrap_or_else(|| "message".to_owned());
                        wire.insert_raw(discriminant.to_owned(), raw_string(&wire_type)?);
                        stats.wire_fields_emitted += 1;
                    }
                    wire
                }
                Item::Reasoning(reasoning) => {
                    let mut wire = self.encode_reasoning_node(protocol, reasoning, diagnostics, stats)?;
                    if !wire.contains_key(discriminant) {
                        let wire_type = variants
                            .iter()
                            .find_map(|(kind, node)| (*node == NodeKind::Reasoning).then(|| kind.clone()))
                            .unwrap_or_else(|| "reasoning".to_owned());
                        wire.insert_raw(discriminant.to_owned(), raw_string(&wire_type)?);
                        stats.wire_fields_emitted += 1;
                    }
                    wire
                }
                Item::ToolCall(call) => self.encode_tool_call_node(protocol, call, diagnostics, stats)?,
                Item::ToolResult(result) => self.encode_tool_result_node(protocol, result, diagnostics, stats)?,
                Item::Opaque { payload, extensions, .. } => {
                    let mut wire = WireObject::parse(payload.get().as_bytes())?;
                    for (key, raw) in extensions.into_entries() {
                        wire.insert_raw(key, raw);
                        stats.wire_fields_preserved += 1;
                    }
                    wire
                }
            };
            if wire.is_empty() {
                continue;
            }
            encoded.push(raw_from_serialize(&wire)?);
        }
        raw_from_serialize(&encoded)
    }

    fn encode_content_value(
        &self,
        protocol: ProtocolId,
        parts: Vec<ContentPart>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
        let mut encoded = Vec::with_capacity(parts.len());
        for part in parts {
            let wire = self.encode_content_part_node(protocol, part, diagnostics, stats)?;
            encoded.push(raw_from_serialize(&wire)?);
        }
        raw_from_serialize(&encoded)
    }

    fn encode_text_list(&self, texts: Vec<String>, text_key: &str, item_type: Option<&str>) -> Result<Box<RawValue>, ProtocolIrError> {
        let mut encoded = Vec::with_capacity(texts.len());
        for text in texts {
            if let Some(item_type) = item_type {
                let mut wire = WireObject::default();
                wire.insert_raw("type".to_owned(), raw_string(item_type)?);
                wire.insert_raw(text_key.to_owned(), raw_string(&text)?);
                encoded.push(raw_from_serialize(&wire)?);
            } else {
                encoded.push(raw_string(&text)?);
            }
        }
        raw_from_serialize(&encoded)
    }

    fn encode_string_map(&self, entries: Vec<(String, String)>) -> Result<Box<RawValue>, ProtocolIrError> {
        let mut wire = WireObject::default();
        for (key, value) in entries {
            wire.insert_raw(key, raw_string(&value)?);
        }
        raw_from_serialize(&wire)
    }

    fn encode_spread_sampling(
        &self,
        protocol: ProtocolId,
        sampling: Sampling,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
        wire_keys: &[String],
    ) -> Result<(), ProtocolIrError> {
        if sampling == Sampling::default() {
            return Ok(());
        }
        let node_wire = self.encode_sampling_node(protocol, sampling, stats)?;
        for (key, raw) in node_wire.into_extensions().into_entries() {
            if wire_keys.iter().any(|allowed| allowed == &key) {
                wire.insert_raw(key, raw);
                stats.wire_fields_emitted += 1;
            } else {
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Encode,
                    NodeKind::Sampling,
                    &key,
                    DiagnosticKind::DroppedOnEncode,
                    "sampling field is not representable at this protocol request level",
                ));
            }
        }
        Ok(())
    }

    fn decode_node<T: DecodeNode>(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<T, ProtocolIrError> {
        let rules = self.registry.node_rules(protocol, Direction::Decode, T::NODE)?;
        let mut state = T::default();
        let mut rest_seen = false;
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        state.decode_field(protocol, &rule.field, raw, false)?;
                    }
                }
                RuleOp::Path { path } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        state.decode_field(protocol, &rule.field, raw, true)?;
                    }
                }
                RuleOp::Enum {
                    wire: key,
                    values,
                    preserve_wire,
                    preserve_unknown,
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let original = preserve_wire.then(|| parse_optional_string(&raw)).flatten();
                        let mapped = match map_enum_decode(protocol, Direction::Decode, T::NODE, &rule.field, &raw, values) {
                            Ok(mapped) => mapped,
                            Err(_error) if *preserve_unknown && original.is_some() => original.clone().expect("checked"),
                            Err(error) => return Err(error),
                        };
                        state.decode_enum(protocol, &rule.field, &mapped)?;
                        if let Some(original) = original {
                            state.extensions_mut().insert_raw(key.clone(), raw_string(&original)?);
                        }
                    }
                }
                RuleOp::Content { wire: key, .. } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let was_null = raw.get().trim() == "null";
                        let content = self.decode_content_value(protocol, &raw, diagnostics, stats)?;
                        state.decode_content(protocol, &rule.field, content, was_null)?;
                    }
                }
                RuleOp::ContentPath { path, .. } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        let content = self.decode_content_value(protocol, &raw, diagnostics, stats)?;
                        state.decode_content(protocol, &rule.field, content, false)?;
                    }
                }
                RuleOp::ContentUrl { path } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        state.decode_content_url(protocol, &rule.field, &raw)?;
                    }
                }
                RuleOp::TextList { wire: key, text_key, .. } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let texts = self.decode_text_list(protocol, &raw, text_key, diagnostics)?;
                        state.decode_text_list(protocol, &rule.field, texts)?;
                    }
                }
                RuleOp::ToolArguments { path, .. } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        state.decode_tool_arguments(protocol, &rule.field, raw)?;
                    }
                }
                RuleOp::PresenceEnum { values, default } => {
                    state.decode_presence_enum(protocol, &rule.field, &wire, values, default)?;
                }
                RuleOp::Rest => {
                    state.decode_rest(protocol, &rule.field, &mut wire, stats)?;
                    rest_seen = true;
                }
                RuleOp::ConstWhen { .. } if T::IGNORE_CONST_WHEN => {}
                RuleOp::Const { .. } => {}
                RuleOp::Unsupported { reason, wire: Some(key) } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        state.extensions_mut().insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            T::NODE,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Unsupported { wire: None, .. } => {}
                _ => {
                    return Err(decode_node_unsupported(protocol, T::NODE, T::LABEL, &rule.field));
                }
            }
        }
        state.finish_decode(protocol, wire, stats, rest_seen)?;
        Ok(state)
    }

    fn decode_message_node(
        &self,
        protocol: ProtocolId,
        wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Message, ProtocolIrError> {
        self.decode_node::<Message>(protocol, wire, diagnostics, stats)
    }

    fn decode_content_part_node(
        &self,
        protocol: ProtocolId,
        wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ContentPart, ProtocolIrError> {
        self.decode_node::<ContentPart>(protocol, wire, diagnostics, stats)
    }

    fn decode_tool_declaration_node(
        &self,
        protocol: ProtocolId,
        wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ToolDeclaration, ProtocolIrError> {
        self.decode_node::<ToolDeclaration>(protocol, wire, diagnostics, stats)
    }

    fn decode_tool_call_node(
        &self,
        protocol: ProtocolId,
        wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ToolCall, ProtocolIrError> {
        self.decode_node::<ToolCall>(protocol, wire, diagnostics, stats)
    }

    fn decode_tool_result_node(
        &self,
        protocol: ProtocolId,
        wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ToolResult, ProtocolIrError> {
        self.decode_node::<ToolResult>(protocol, wire, diagnostics, stats)
    }

    fn decode_reasoning_node(
        &self,
        protocol: ProtocolId,
        wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Reasoning, ProtocolIrError> {
        self.decode_node::<Reasoning>(protocol, wire, diagnostics, stats)
    }

    fn encode_node<T: EncodeNode>(
        &self,
        protocol: ProtocolId,
        mut state: T,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self.registry.node_rules(protocol, Direction::Encode, T::ENCODE_NODE)?;
        self.collect_node_unsupported_diagnostics(protocol, T::ENCODE_NODE, &rules, |field| state.field_present(field), diagnostics);
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    let raw = state.field_raw(protocol, &rule.field, rule, false)?;
                    emit_encoded_field(protocol, T::ENCODE_NODE, rule, &mut wire, Some(key), None, raw, stats)?;
                }
                RuleOp::Path { path } => {
                    let raw = state.field_raw(protocol, &rule.field, rule, true)?;
                    emit_encoded_field(protocol, T::ENCODE_NODE, rule, &mut wire, None, Some(path), raw, stats)?;
                }
                RuleOp::Enum {
                    wire: key,
                    values,
                    preserve_unknown,
                    ..
                } => {
                    let value = state.enum_value(protocol, &rule.field)?;
                    emit_encoded_enum(
                        protocol,
                        T::ENCODE_NODE,
                        &rule.field,
                        key,
                        values,
                        *preserve_unknown,
                        &value,
                        &mut wire,
                        stats,
                    )?;
                }
                RuleOp::Unsupported { .. } | RuleOp::Const { .. } => {}
                _ => state.encode_custom(self, protocol, rule, &mut wire, diagnostics, stats)?,
            }
        }
        for (key, raw) in state.take_extensions().into_entries() {
            if T::MERGE_EXTENSIONS {
                merge_extension_field(&mut wire, key, raw)?;
            } else {
                wire.insert_raw(key, raw);
            }
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_content_parts(
        &self,
        protocol: ProtocolId,
        content: Vec<ContentPart>,
        collapse: bool,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
        if collapse && content.len() == 1 && content[0].kind == ContentPartKind::Text && content[0].extensions.is_empty() {
            if let Some(text) = content[0].text.as_deref() {
                return raw_string(text);
            }
        }
        self.encode_content_value(protocol, content, diagnostics, stats)
    }

    fn encode_message_node(
        &self,
        protocol: ProtocolId,
        message: Message,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        self.encode_node::<Message>(protocol, message, diagnostics, stats)
    }

    fn encode_content_part_node(
        &self,
        protocol: ProtocolId,
        part: ContentPart,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        self.encode_node::<ContentPart>(protocol, part, diagnostics, stats)
    }

    fn encode_tool_declaration_node(
        &self,
        protocol: ProtocolId,
        declaration: ToolDeclaration,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        self.encode_node::<ToolDeclaration>(protocol, declaration, diagnostics, stats)
    }

    fn encode_tool_call_node(
        &self,
        protocol: ProtocolId,
        call: ToolCall,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        self.encode_node::<ToolCall>(protocol, call, diagnostics, stats)
    }

    fn encode_tool_result_node(
        &self,
        protocol: ProtocolId,
        result: ToolResult,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        self.encode_node::<ToolResult>(protocol, result, diagnostics, stats)
    }

    fn encode_reasoning_node(
        &self,
        protocol: ProtocolId,
        reasoning: Reasoning,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        self.encode_node::<Reasoning>(protocol, reasoning, diagnostics, stats)
    }

    fn collect_node_unsupported_diagnostics(
        &self,
        protocol: ProtocolId,
        node: NodeKind,
        rules: &NodeRuleSet,
        field_present: impl Fn(&str) -> bool,
        diagnostics: &mut Vec<ConversionDiagnostic>,
    ) {
        for unsupported in &rules.unsupported {
            if field_present(&unsupported.field) {
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Encode,
                    node,
                    &unsupported.field,
                    DiagnosticKind::DroppedOnEncode,
                    &unsupported.reason,
                ));
            }
        }
        if let Some(reason) = &rules.unsupported_all {
            if let Some(schema) = schema_for(node) {
                for field in schema.fields {
                    if rules.explicit_rule(field).is_none() && !rules.has_explicit_unsupported(field) && field_present(field) {
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Encode,
                            node,
                            *field,
                            DiagnosticKind::DroppedOnEncode,
                            reason,
                        ));
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_item_stream_source(
        &self,
        protocol: ProtocolId,
        source: &ItemStreamSource,
        raw: &RawValue,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Vec<Item>, ProtocolIrError> {
        if let Some(role) = source.text_message_role.as_deref() {
            let trimmed = raw.get().trim();
            if trimmed == "null" {
                return Ok(Vec::new());
            }
            let mut message_extensions = Extensions::default();
            let content = if let Some(object_wire) = source.text_object_wire.as_deref() {
                if trimmed.starts_with('{') {
                    let mut object = WireObject::parse(raw.get().as_bytes())?;
                    let content_raw = object
                        .take(object_wire)
                        .unwrap_or_else(|| serde_json::value::to_raw_value(&Vec::<serde_json::Value>::new()).expect("empty array raw value"));
                    message_extensions = Extensions::from_entries(object.into_extensions().into_entries());
                    self.decode_content_value(protocol, &content_raw, diagnostics, stats)?
                } else if trimmed.starts_with('"') {
                    let text: String = serde_json::from_str(trimmed)?;
                    vec![ContentPart {
                        kind: ContentPartKind::Text,
                        text: Some(text),
                        ..ContentPart::default()
                    }]
                } else if trimmed.starts_with('[') {
                    self.decode_content_value(protocol, raw, diagnostics, stats)?
                } else {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::Request,
                        field: source.wire.clone(),
                        message: "text message source must be an object, string or content array".to_owned(),
                    });
                }
            } else if trimmed.starts_with('"') {
                let text: String = serde_json::from_str(trimmed)?;
                vec![ContentPart {
                    kind: ContentPartKind::Text,
                    text: Some(text),
                    ..ContentPart::default()
                }]
            } else if trimmed.starts_with('[') {
                self.decode_content_value(protocol, raw, diagnostics, stats)?
            } else {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Decode,
                    node: NodeKind::Request,
                    field: source.wire.clone(),
                    message: "text message source must be a string or content array".to_owned(),
                });
            };
            return Ok(vec![Item::Message(Message {
                role: Role::from_ir_name(role),
                content,
                content_was_null: false,
                name: None,
                extensions: message_extensions,
            })]);
        }
        let discriminant = source.discriminant.as_deref().unwrap_or_default();
        self.decode_item_stream(
            protocol,
            raw,
            source.item_field.as_deref(),
            discriminant,
            &source.variants,
            source.default_node,
            diagnostics,
            stats,
        )
    }

    fn encode_text_message_source(
        &self,
        protocol: ProtocolId,
        role: &str,
        object_wire: Option<&str>,
        items: &mut Vec<Item>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        let mut content = Vec::new();
        let mut extensions = Extensions::default();
        let mut found = false;
        let mut remaining = Vec::with_capacity(items.len());
        for item in items.drain(..) {
            match item {
                Item::Message(message) if message.role.as_ir_name() == role => {
                    found = true;
                    content.extend(message.content);
                    for (key, raw) in message.extensions.into_entries() {
                        extensions.insert_raw(key, raw);
                    }
                }
                other => remaining.push(other),
            }
        }
        *items = remaining;
        if !found || content.is_empty() {
            return Ok(None);
        }
        if let Some(object_wire) = object_wire {
            let content_raw = self.encode_content_value(protocol, content, diagnostics, stats)?;
            let mut object = WireObject::default();
            object.insert_raw(object_wire.to_owned(), content_raw);
            for (key, raw) in extensions.into_entries() {
                object.insert_raw(key, raw);
                stats.wire_fields_preserved += 1;
            }
            return Ok(Some(serde_json::value::to_raw_value(&object)?));
        }
        let raw = if content.len() == 1 && content[0].kind == ContentPartKind::Text && content[0].extensions.is_empty() {
            if let Some(text) = content[0].text.as_deref() {
                raw_string(text)?
            } else {
                self.encode_content_value(protocol, content, diagnostics, stats)?
            }
        } else {
            self.encode_content_value(protocol, content, diagnostics, stats)?
        };
        Ok(Some(raw))
    }

    fn decode_item_stream(
        &self,
        protocol: ProtocolId,
        raw: &RawValue,
        item_field: Option<&str>,
        discriminant: &str,
        variants: &std::collections::BTreeMap<String, ItemVariantSpec>,
        default_node: Option<NodeKind>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Vec<Item>, ProtocolIrError> {
        let elements: Vec<Box<RawValue>> = serde_json::from_str(raw.get())?;
        let mut items = Vec::new();
        for element in elements {
            let mut wrapper = WireObject::parse(element.get().as_bytes())?;
            let item_raw = if let Some(field) = item_field {
                let Some(item_raw) = wrapper.take(field) else {
                    items.push(Item::Opaque {
                        kind: String::new(),
                        payload: element,
                        extensions: Extensions::default(),
                    });
                    continue;
                };
                Some(item_raw)
            } else {
                None
            };
            let source_raw = item_raw.as_deref().map(|raw| raw.get()).unwrap_or(element.get());
            let mut source = WireObject::parse(source_raw.as_bytes())?;
            let discriminant_value = source.get(discriminant).and_then(|value| parse_optional_string(value));
            let variant = discriminant_value.as_deref().and_then(|key| variants.get(key));
            let concrete_node = match variant {
                Some(spec) => Some(spec.node),
                None => default_node,
            };
            let Some(node) = concrete_node else {
                items.push(Item::Opaque {
                    kind: discriminant_value.unwrap_or_default(),
                    payload: element,
                    extensions: Extensions::default(),
                });
                continue;
            };
            let mut embedded_raw = Vec::new();
            let mut content_extracted: Vec<(NodeKind, Box<RawValue>)> = Vec::new();
            if let Some(spec) = variant {
                for embedded in &spec.embedded {
                    if let Some(raw_list) = source.take(&embedded.wire) {
                        if raw_list.get().trim() != "null" {
                            embedded_raw.push((embedded.node, raw_list));
                        }
                    }
                }
                for content in &spec.content_embedded {
                    if let Some(raw_list) = source.take(&content.wire) {
                        if !raw_list.get().trim_start().starts_with('[') {
                            source.insert_raw(content.wire.clone(), raw_list);
                            continue;
                        }
                        stats.wire_fields_consumed += 1;
                        let blocks: Vec<Box<RawValue>> = serde_json::from_str(raw_list.get())?;
                        let mut remaining = Vec::new();
                        for block in blocks {
                            let block_wire = WireObject::parse(block.get().as_bytes())?;
                            let kind = block_wire.get(&content.discriminant).and_then(|value| parse_optional_string(value));
                            let embedded_node = kind.as_deref().and_then(|key| content.variants.get(key)).copied().or_else(|| {
                                content
                                    .presence_variants
                                    .iter()
                                    .find(|(field, _)| block_wire.contains_key(field))
                                    .map(|(_, node)| *node)
                            });
                            if let Some(embedded_node) = embedded_node {
                                content_extracted.push((embedded_node, block));
                            } else {
                                remaining.push(block);
                            }
                        }
                        source.insert_raw(content.wire.clone(), raw_from_serialize(&remaining)?);
                    }
                }
                if let Some(wrap) = &spec.wrap {
                    let mut wrapped = WireObject::default();
                    for (key, value) in &wrap.inject {
                        wrapped.insert_raw(key.clone(), serde_json::value::to_raw_value(value)?);
                    }
                    let mut array_buf = String::with_capacity(source_raw.len() + 2);
                    array_buf.push('[');
                    array_buf.push_str(source_raw);
                    array_buf.push(']');
                    let array_raw: Box<RawValue> = serde_json::from_str(&array_buf)?;
                    wrapped.insert_raw(wrap.wire_field.clone(), array_raw);
                    source = wrapped;
                }
            }
            items.push(self.decode_stream_item_node(protocol, node, source, diagnostics, stats)?);
            for (embedded_node, raw_list) in embedded_raw {
                let embedded_elements: Vec<Box<RawValue>> = serde_json::from_str(raw_list.get())?;
                for embedded_element in embedded_elements {
                    let embedded_wire = WireObject::parse(embedded_element.get().as_bytes())?;
                    items.push(self.decode_stream_item_node(protocol, embedded_node, embedded_wire, diagnostics, stats)?);
                }
            }
            for (content_node, block) in content_extracted {
                let block_wire = WireObject::parse(block.get().as_bytes())?;
                items.push(self.decode_stream_item_node(protocol, content_node, block_wire, diagnostics, stats)?);
            }
        }
        Ok(items)
    }

    fn decode_stream_item_node(
        &self,
        protocol: ProtocolId,
        node: NodeKind,
        wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Item, ProtocolIrError> {
        match node {
            NodeKind::Message => Ok(Item::Message(self.decode_message_node(protocol, wire, diagnostics, stats)?)),
            NodeKind::ToolCall => Ok(Item::ToolCall(self.decode_tool_call_node(protocol, wire, diagnostics, stats)?)),
            NodeKind::ToolResult => Ok(Item::ToolResult(self.decode_tool_result_node(protocol, wire, diagnostics, stats)?)),
            NodeKind::Reasoning => Ok(Item::Reasoning(self.decode_reasoning_node(protocol, wire, diagnostics, stats)?)),
            other => Err(ProtocolIrError::Schema(format!(
                "{}: item stream node {} is not supported",
                protocol.as_str(),
                other.as_str()
            ))),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_item_stream(
        &self,
        protocol: ProtocolId,
        items: Vec<Item>,
        item_field: Option<&str>,
        index_field: Option<&str>,
        discriminant: &str,
        variants: &std::collections::BTreeMap<String, ItemVariantSpec>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
        let mut queue: std::collections::VecDeque<Item> = items.into();
        let mut elements: Vec<Box<RawValue>> = Vec::new();
        while let Some(item) = queue.pop_front() {
            match item {
                Item::Message(message) => {
                    let role = message.role.as_ir_name().to_owned();
                    let mut wire = self.encode_message_node(protocol, message, diagnostics, stats)?;
                    if let Some((_, spec)) = variants.iter().find(|(_, spec)| {
                        spec.wrap
                            .as_ref()
                            .is_some_and(|wrap| wrap.inject.get("role").and_then(|value| value.as_str()) == Some(role.as_str()))
                    }) {
                        let wrap = spec.wrap.as_ref().expect("wrap checked");
                        let content_raw = wire.take(&wrap.wire_field).ok_or_else(|| {
                            ProtocolIrError::Schema(format!("{}: wrapped message produced no {} field", protocol.as_str(), wrap.wire_field))
                        })?;
                        let mut block_elements: Vec<Box<RawValue>> = serde_json::from_str(content_raw.get())?;
                        if block_elements.len() != 1 {
                            return Err(ProtocolIrError::Schema(format!(
                                "{}: wrapped message must produce exactly one content block",
                                protocol.as_str()
                            )));
                        }
                        let block_wire = WireObject::parse(block_elements.remove(0).get().as_bytes())?;
                        self.push_stream_element(&mut elements, block_wire, item_field, index_field)?;
                        continue;
                    }
                    let discriminant_value = wire.get(discriminant).and_then(|value| parse_optional_string(value));
                    if let Some(spec) = discriminant_value.as_deref().and_then(|key| variants.get(key)) {
                        for embedded in &spec.embedded {
                            let mut encoded_children = Vec::new();
                            while queue.front().is_some_and(|next| item_matches_node(next, embedded.node)) {
                                let child = queue.pop_front().expect("front checked");
                                let child_wire = self.encode_embedded_item_node(protocol, embedded.node, child, diagnostics, stats)?;
                                encoded_children.push(raw_from_serialize(&child_wire)?);
                            }
                            if !encoded_children.is_empty() {
                                wire.insert_raw(embedded.wire.clone(), raw_from_serialize(&encoded_children)?);
                                stats.wire_fields_emitted += 1;
                            }
                        }
                        for content in &spec.content_embedded {
                            let mut encoded_blocks = Vec::new();
                            while let Some(next) = queue.front() {
                                let Some(next_node) = item_node_kind(next) else {
                                    break;
                                };
                                if !content.variants.values().any(|node| *node == next_node)
                                    && !content.presence_variants.values().any(|node| *node == next_node)
                                {
                                    break;
                                }
                                let child = queue.pop_front().expect("front checked");
                                let block = self.encode_embedded_item_node(protocol, next_node, child, diagnostics, stats)?;
                                encoded_blocks.push(raw_from_serialize(&block)?);
                            }
                            if !encoded_blocks.is_empty() {
                                let mut blocks = match wire.take(&content.wire) {
                                    Some(existing) => {
                                        if !existing.get().trim_start().starts_with('[') {
                                            return Err(ProtocolIrError::Schema(format!(
                                                "{}: content embedded target {} must be an array",
                                                protocol.as_str(),
                                                content.wire
                                            )));
                                        }
                                        serde_json::from_str::<Vec<Box<RawValue>>>(existing.get())?
                                    }
                                    None => Vec::new(),
                                };
                                blocks.extend(encoded_blocks);
                                wire.insert_raw(content.wire.clone(), raw_from_serialize(&blocks)?);
                                stats.wire_fields_emitted += 1;
                            }
                        }
                    }
                    self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                }
                Item::ToolResult(result) => {
                    if let Some((variant_key, content)) = find_content_parent(variants, NodeKind::ToolResult) {
                        let wire = self.encode_content_parent_message(
                            protocol,
                            variant_key,
                            content,
                            Item::ToolResult(result),
                            &mut queue,
                            diagnostics,
                            stats,
                        )?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                    } else {
                        let wire = self.encode_tool_result_node(protocol, result, diagnostics, stats)?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                    }
                }
                Item::Reasoning(reasoning) => {
                    if let Some((variant_key, content)) = find_content_parent(variants, NodeKind::Reasoning) {
                        let wire = self.encode_content_parent_message(
                            protocol,
                            variant_key,
                            content,
                            Item::Reasoning(reasoning),
                            &mut queue,
                            diagnostics,
                            stats,
                        )?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                    } else {
                        let wire = self.encode_reasoning_node(protocol, reasoning, diagnostics, stats)?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                    }
                }
                Item::Opaque { payload, extensions, .. } => {
                    let mut wire = WireObject::parse(payload.get().as_bytes())?;
                    for (key, raw) in extensions.into_entries() {
                        wire.insert_raw(key, raw);
                        stats.wire_fields_preserved += 1;
                    }
                    self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                }
                Item::ToolCall(call) => {
                    if let Some((variant_key, content)) = find_content_parent(variants, NodeKind::ToolCall) {
                        let wire =
                            self.encode_content_parent_message(protocol, variant_key, content, Item::ToolCall(call), &mut queue, diagnostics, stats)?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                        continue;
                    }
                    if variants.values().any(|spec| spec.node == NodeKind::ToolCall) {
                        let wire = self.encode_tool_call_node(protocol, call, diagnostics, stats)?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                        continue;
                    }
                    let mut calls = vec![call];
                    while matches!(queue.front(), Some(Item::ToolCall(_))) {
                        if let Some(Item::ToolCall(next)) = queue.pop_front() {
                            calls.push(next);
                        }
                    }
                    let parent = variants.iter().find_map(|(key, spec)| {
                        spec.embedded
                            .iter()
                            .position(|embedded| embedded.node == NodeKind::ToolCall)
                            .map(|index| (key.clone(), index))
                    });
                    let Some((variant_key, embedded_index)) = parent else {
                        return Err(ProtocolIrError::Schema(format!(
                            "{}: no item stream variant embeds tool calls",
                            protocol.as_str()
                        )));
                    };
                    let embedded_wire = variants.get(&variant_key).expect("variant key from iterator").embedded[embedded_index]
                        .wire
                        .clone();
                    let mut wire = WireObject::default();
                    wire.insert_raw(discriminant.to_owned(), raw_string(&variant_key)?);
                    let mut encoded_calls = Vec::with_capacity(calls.len());
                    for call in calls {
                        let call_wire = self.encode_tool_call_node(protocol, call, diagnostics, stats)?;
                        encoded_calls.push(raw_from_serialize(&call_wire)?);
                    }
                    wire.insert_raw(embedded_wire, raw_from_serialize(&encoded_calls)?);
                    stats.wire_fields_emitted += 1;
                    self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                }
            }
        }
        raw_from_serialize(&elements)
    }

    fn message_ir_role_for_variant(&self, protocol: ProtocolId, variant_key: &str) -> String {
        if let Ok(rules) = self.registry.node_rules(protocol, Direction::Encode, NodeKind::Message) {
            for rule in &rules.rules {
                if rule.field == "role" {
                    if let RuleOp::Enum { values, .. } = &rule.op {
                        if let Some(ir_role) = values.get(variant_key) {
                            return ir_role.clone();
                        }
                    }
                }
            }
        }
        variant_key.to_owned()
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_content_parent_message(
        &self,
        protocol: ProtocolId,
        variant_key: &str,
        content: &ContentEmbeddedSpec,
        first: Item,
        queue: &mut std::collections::VecDeque<Item>,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let first_node = item_node_kind(&first)
            .ok_or_else(|| ProtocolIrError::Schema(format!("{}: content embedded parent received opaque item", protocol.as_str())))?;
        let mut blocks = vec![raw_from_serialize(&self.encode_embedded_item_node(
            protocol,
            first_node,
            first,
            diagnostics,
            stats,
        )?)?];
        while let Some(next) = queue.front() {
            let Some(next_node) = item_node_kind(next) else {
                break;
            };
            if !content.variants.values().any(|node| *node == next_node) && !content.presence_variants.values().any(|node| *node == next_node) {
                break;
            }
            let child = queue.pop_front().expect("front checked");
            let block = self.encode_embedded_item_node(protocol, next_node, child, diagnostics, stats)?;
            blocks.push(raw_from_serialize(&block)?);
        }
        let message = Message {
            role: Role::from_ir_name(&self.message_ir_role_for_variant(protocol, variant_key)),
            content: Vec::new(),
            ..Message::default()
        };
        let mut wire = self.encode_message_node(protocol, message, diagnostics, stats)?;
        wire.insert_raw(content.wire.clone(), raw_from_serialize(&blocks)?);
        stats.wire_fields_emitted += 1;
        Ok(wire)
    }

    fn encode_embedded_item_node(
        &self,
        protocol: ProtocolId,
        node: NodeKind,
        item: Item,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        match (node, item) {
            (NodeKind::Message, Item::Message(message)) => self.encode_message_node(protocol, message, diagnostics, stats),
            (NodeKind::ToolCall, Item::ToolCall(call)) => self.encode_tool_call_node(protocol, call, diagnostics, stats),
            (NodeKind::ToolResult, Item::ToolResult(result)) => self.encode_tool_result_node(protocol, result, diagnostics, stats),
            (NodeKind::Reasoning, Item::Reasoning(reasoning)) => self.encode_reasoning_node(protocol, reasoning, diagnostics, stats),
            (expected, actual) => Err(ProtocolIrError::Schema(format!(
                "{}: embedded item {} does not match declared node {}",
                protocol.as_str(),
                item_node_label(&actual),
                expected.as_str()
            ))),
        }
    }

    fn push_stream_element(
        &self,
        elements: &mut Vec<Box<RawValue>>,
        wire: WireObject,
        item_field: Option<&str>,
        index_field: Option<&str>,
    ) -> Result<(), ProtocolIrError> {
        if let Some(field) = item_field {
            let mut wrapper = WireObject::default();
            if let Some(index_field) = index_field {
                wrapper.insert_raw(index_field.to_owned(), raw_from_serialize(&elements.len())?);
            }
            wrapper.insert_raw(field.to_owned(), raw_from_serialize(&wire)?);
            elements.push(raw_from_serialize(&wrapper)?);
        } else {
            elements.push(raw_from_serialize(&wire)?);
        }
        Ok(())
    }

    fn predicate_matches(&self, protocol: ProtocolId, rule: &FieldRule, wire: &WireObject) -> Result<bool, ProtocolIrError> {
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

    fn predicate_matches_encode(&self, protocol: ProtocolId, rule: &FieldRule) -> Result<bool, ProtocolIrError> {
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
                    if !rules.explicit_rule(field).is_some() && !rules.has_explicit_unsupported(field) && request_field_present(request, field) {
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
                    if rules.explicit_rule(field).is_none() && !rules.has_explicit_unsupported(field) && response_field_present(response, field) {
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

enum RootDecode<'a> {
    Request(&'a mut CanonicalRequest),
    Response(&'a mut CanonicalResponse),
}

impl RootDecode<'_> {
    fn node(&self) -> NodeKind {
        match self {
            Self::Request(_) => NodeKind::Request,
            Self::Response(_) => NodeKind::Response,
        }
    }
    fn kind(&self) -> &'static str {
        if self.node() == NodeKind::Request {
            "request"
        } else {
            "response"
        }
    }
    fn invalid_op(&self, p: ProtocolId, dir: Direction, rl: &FieldRule) -> ProtocolIrError {
        invalid_field(p, dir, self.node(), &rl.field, format!("table op is not valid on {} fields", self.kind()))
    }
    fn assign_items(&mut self, items: Vec<Item>, present: bool) {
        match self {
            Self::Request(v) => v.items = items,
            Self::Response(v) => {
                v.items = items;
                if present {
                    v.items_present = true;
                }
            }
        }
    }
    fn extend_items(&mut self, items: Vec<Item>) {
        match self {
            Self::Request(v) => v.items.extend(items),
            Self::Response(v) => v.items.extend(items),
        }
    }
    fn mark_status_present(&mut self, field: &str) {
        if field == "status" {
            if let Self::Response(v) = self {
                v.status_present = true;
            }
        }
    }
}

enum RootEncode<'a> {
    Request(&'a mut CanonicalRequest),
    Response(&'a mut CanonicalResponse),
}

impl RootEncode<'_> {
    fn node(&self) -> NodeKind {
        match self {
            Self::Request(_) => NodeKind::Request,
            Self::Response(_) => NodeKind::Response,
        }
    }
    fn kind(&self) -> &'static str {
        if self.node() == NodeKind::Request {
            "request"
        } else {
            "response"
        }
    }
    fn invalid_op(&self, p: ProtocolId, dir: Direction, rl: &FieldRule) -> ProtocolIrError {
        invalid_field(p, dir, self.node(), &rl.field, format!("table op is not valid on {} fields", self.kind()))
    }
    fn value(&mut self, p: ProtocolId, field: &str) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        match self {
            Self::Request(v) => encode_request_value(p, field, v),
            Self::Response(v) => encode_response_value(p, field, v),
        }
    }
    fn take_items(&mut self) -> Vec<Item> {
        let items = match self {
            Self::Request(v) => &mut v.items,
            Self::Response(v) => &mut v.items,
        };
        std::mem::take(items)
    }
    fn has_items(&self) -> bool {
        match self {
            Self::Request(v) => !v.items.is_empty(),
            Self::Response(v) => !v.items.is_empty() || v.items_present,
        }
    }
    fn field_present(&self, field: &str) -> bool {
        match self {
            Self::Request(v) => request_field_present(v, field),
            Self::Response(v) => response_field_present(v, field),
        }
    }
    fn enum_emit(&self, field: &str) -> bool {
        match self {
            Self::Request(_) => true,
            Self::Response(v) => field != "status" || v.status_present,
        }
    }
}
trait EncodeNode {
    const ENCODE_NODE: NodeKind;
    const ENCODE_LABEL: &'static str;
    const MERGE_EXTENSIONS: bool = false;

    fn field_present(&self, field: &str) -> bool;
    fn field_raw(&mut self, protocol: ProtocolId, field: &str, rule: &FieldRule, path: bool) -> Result<Option<Box<RawValue>>, ProtocolIrError>;
    fn enum_value(&self, protocol: ProtocolId, field: &str) -> Result<String, ProtocolIrError> {
        Err(encode_node_unsupported(protocol, Self::ENCODE_NODE, Self::ENCODE_LABEL, field))
    }
    fn encode_custom(
        &mut self,
        _: &ProtocolIrEngine,
        protocol: ProtocolId,
        rule: &FieldRule,
        _: &mut WireObject,
        _: &mut Vec<ConversionDiagnostic>,
        _: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        Err(encode_node_unsupported(protocol, Self::ENCODE_NODE, Self::ENCODE_LABEL, &rule.field))
    }
    fn take_extensions(&mut self) -> Extensions;
}

fn encode_node_unsupported(protocol: ProtocolId, node: NodeKind, label: &str, field: &str) -> ProtocolIrError {
    invalid_field(
        protocol,
        Direction::Encode,
        node,
        field,
        format!("{label} encoder encountered unsupported table op"),
    )
}

fn encode_node_field_error(protocol: ProtocolId, node: NodeKind, label: &str, path: bool, field: &str) -> ProtocolIrError {
    let suffix = if path { " path encoder" } else { " encoder" };
    invalid_field(
        protocol,
        Direction::Encode,
        node,
        field,
        format!("{label}{suffix} does not support field"),
    )
}

fn emit_encoded_field(
    protocol: ProtocolId,
    node: NodeKind,
    rule: &FieldRule,
    wire: &mut WireObject,
    key: Option<&str>,
    path: Option<&Vec<String>>,
    raw: Option<Box<RawValue>>,
    stats: &mut EngineStats,
) -> Result<(), ProtocolIrError> {
    let Some(raw) = raw else {
        if rule.required {
            return Err(missing_required(protocol, Direction::Encode, node, rule));
        }
        return Ok(());
    };
    if let Some(key) = key {
        wire.insert_raw(key.to_owned(), raw);
    } else if let Some(path) = path {
        insert_path_raw(wire, path, raw)?;
    }
    stats.wire_fields_emitted += 1;
    Ok(())
}

fn emit_encoded_enum(
    protocol: ProtocolId,
    node: NodeKind,
    field: &str,
    key: &str,
    values: &std::collections::BTreeMap<String, String>,
    preserve_unknown: bool,
    value: &str,
    wire: &mut WireObject,
    stats: &mut EngineStats,
) -> Result<(), ProtocolIrError> {
    let wire_value = match map_enum_encode(protocol, Direction::Encode, node, field, &raw_string(value)?, values) {
        Ok(mapped) => mapped,
        Err(_) if preserve_unknown => value.to_owned(),
        Err(error) => return Err(error),
    };
    wire.insert_raw(key.to_owned(), raw_string(&wire_value)?);
    stats.wire_fields_emitted += 1;
    Ok(())
}

impl EncodeNode for Message {
    const ENCODE_NODE: NodeKind = NodeKind::Message;
    const ENCODE_LABEL: &'static str = "message";

    fn field_present(&self, field: &str) -> bool {
        message_field_present(self, field)
    }

    fn field_raw(&mut self, p: ProtocolId, f: &str, _: &FieldRule, path: bool) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        if path {
            return Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, f));
        }
        match f {
            "role" => Ok(Some(raw_string(self.role.as_ir_name())?)),
            "name" => self.name.as_deref().map(raw_string).transpose(),
            _ => Err(encode_node_field_error(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, false, f)),
        }
    }

    fn enum_value(&self, p: ProtocolId, f: &str) -> Result<String, ProtocolIrError> {
        if f != "role" {
            return Err(invalid_field(
                p,
                Direction::Encode,
                Self::ENCODE_NODE,
                f,
                "message enum encoder does not support field",
            ));
        }
        Ok(self.role.as_ir_name().to_owned())
    }

    fn encode_custom(
        &mut self,
        engine: &ProtocolIrEngine,
        p: ProtocolId,
        rule: &FieldRule,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let RuleOp::Content { wire: key, collapse } = &rule.op else {
            return Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, &rule.field));
        };
        let content = std::mem::take(&mut self.content);
        if content.is_empty() && self.content_was_null && p == ProtocolId::OpenaiChat {
            wire.insert_raw(key.clone(), null_raw()?);
            stats.wire_fields_emitted += 1;
            return Ok(());
        }
        if content.is_empty() && !rule.required {
            return Ok(());
        }
        let raw = engine.encode_content_parts(p, content, *collapse, diagnostics, stats)?;
        wire.insert_raw(key.clone(), raw);
        stats.wire_fields_emitted += 1;
        Ok(())
    }

    fn take_extensions(&mut self) -> Extensions {
        std::mem::take(&mut self.extensions)
    }
}

impl EncodeNode for ContentPart {
    const ENCODE_NODE: NodeKind = NodeKind::ContentPart;
    const ENCODE_LABEL: &'static str = "content part";
    const MERGE_EXTENSIONS: bool = true;

    fn field_present(&self, field: &str) -> bool {
        content_part_field_present(self, field)
    }

    fn field_raw(&mut self, p: ProtocolId, f: &str, _: &FieldRule, path: bool) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        let value = match f {
            "text" => self.text.as_deref(),
            "url" => self.url.as_deref(),
            "data" => self.data.as_deref(),
            "media_type" => self.media_type.as_deref(),
            _ => return Err(encode_node_field_error(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, path, f)),
        };
        value.map(raw_string).transpose()
    }

    fn enum_value(&self, _: ProtocolId, _: &str) -> Result<String, ProtocolIrError> {
        Ok(self.kind.as_ir_name().to_owned())
    }

    fn encode_custom(
        &mut self,
        _: &ProtocolIrEngine,
        p: ProtocolId,
        rule: &FieldRule,
        wire: &mut WireObject,
        _: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        match &rule.op {
            RuleOp::PresenceEnum { .. } => Ok(()),
            RuleOp::ContentUrl { path } => {
                let value = self.url.clone().or_else(|| {
                    self.data
                        .as_ref()
                        .map(|data| format!("data:{};base64,{data}", self.media_type.as_deref().unwrap_or("application/octet-stream")))
                });
                let raw = value.map(|v| raw_string(&v)).transpose()?;
                emit_encoded_field(p, Self::ENCODE_NODE, rule, wire, None, Some(path), raw, stats)
            }
            RuleOp::ConstWhen { path, present_field, value } => {
                if content_part_field_present(self, present_field) {
                    insert_path_raw(wire, path, raw_string(value)?)?;
                    stats.wire_fields_emitted += 1;
                }
                Ok(())
            }
            _ => Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, &rule.field)),
        }
    }

    fn take_extensions(&mut self) -> Extensions {
        std::mem::take(&mut self.extensions)
    }
}

impl EncodeNode for ToolDeclaration {
    const ENCODE_NODE: NodeKind = NodeKind::ToolDeclaration;
    const ENCODE_LABEL: &'static str = "tool declaration";

    fn field_present(&self, field: &str) -> bool {
        tool_declaration_field_present(self, field)
    }

    fn field_raw(&mut self, p: ProtocolId, f: &str, rule: &FieldRule, path: bool) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        let mut value = match f {
            "kind" => Some(self.kind.as_ir_name()),
            "name" => self.name.clone(),
            "description" => self.description.clone(),
            _ => return Err(encode_node_field_error(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, path, f)),
        };
        if rule.omit_when.as_deref().is_some_and(|omit| value.as_deref() == Some(omit)) {
            value = None;
        }
        value.map(|v| raw_string(&v)).transpose()
    }

    fn encode_custom(
        &mut self,
        _: &ProtocolIrEngine,
        p: ProtocolId,
        rule: &FieldRule,
        wire: &mut WireObject,
        _: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        if !matches!(rule.op, RuleOp::Rest) {
            return Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, &rule.field));
        }
        if let Some(payload) = self.payload.take() {
            let object = WireObject::parse(payload.get().as_bytes())?;
            for (key, raw) in object.into_extensions().into_entries() {
                merge_extension_field(wire, key, raw)?;
                stats.wire_fields_preserved += 1;
            }
        }
        Ok(())
    }

    fn take_extensions(&mut self) -> Extensions {
        std::mem::take(&mut self.extensions)
    }
}

impl EncodeNode for ToolCall {
    const ENCODE_NODE: NodeKind = NodeKind::ToolCall;
    const ENCODE_LABEL: &'static str = "tool call";
    const MERGE_EXTENSIONS: bool = true;

    fn field_present(&self, field: &str) -> bool {
        tool_call_field_present(self, field)
    }

    fn field_raw(&mut self, p: ProtocolId, f: &str, rule: &FieldRule, path: bool) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        match f {
            "id" => {
                if path && self.id.is_empty() && rule.omit_when.as_deref() == Some("") {
                    Ok(None)
                } else {
                    Ok(Some(raw_string(&self.id)?))
                }
            }
            "name" => Ok(Some(raw_string(&self.name)?)),
            "namespace" => self.namespace.as_deref().map(raw_string).transpose(),
            "arguments" => Ok(self.arguments.take()),
            _ => Err(encode_node_field_error(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, path, f)),
        }
    }

    fn enum_value(&self, _: ProtocolId, _: &str) -> Result<String, ProtocolIrError> {
        Ok(self.kind.as_ir_name().to_owned())
    }

    fn encode_custom(
        &mut self,
        _: &ProtocolIrEngine,
        p: ProtocolId,
        rule: &FieldRule,
        wire: &mut WireObject,
        _: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let RuleOp::ToolArguments {
            path,
            wire_shape,
            malformed_wrapper_field,
        } = &rule.op
        else {
            return Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, &rule.field));
        };
        if rule.field != "arguments" {
            return Err(invalid_field(
                p,
                Direction::Encode,
                Self::ENCODE_NODE,
                &rule.field,
                "tool arguments encoder does not support field",
            ));
        }
        let raw = match self.arguments.take() {
            Some(raw) => Some(encode_tool_arguments(raw, *wire_shape, malformed_wrapper_field.as_deref())?),
            None => None,
        };
        emit_encoded_field(p, Self::ENCODE_NODE, rule, wire, None, Some(path), raw, stats)
    }

    fn take_extensions(&mut self) -> Extensions {
        std::mem::take(&mut self.extensions)
    }
}

impl EncodeNode for ToolResult {
    const ENCODE_NODE: NodeKind = NodeKind::ToolResult;
    const ENCODE_LABEL: &'static str = "tool result";
    const MERGE_EXTENSIONS: bool = true;

    fn field_present(&self, field: &str) -> bool {
        tool_result_field_present(self, field)
    }

    fn field_raw(&mut self, p: ProtocolId, f: &str, rule: &FieldRule, path: bool) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        match f {
            "call_id" => {
                if path && self.call_id.is_empty() && rule.omit_when.as_deref() == Some("") {
                    Ok(None)
                } else {
                    Ok(Some(raw_string(&self.call_id)?))
                }
            }
            "name" => self.name.as_deref().map(raw_string).transpose(),
            "is_error" => self.is_error.then(|| raw_from_serialize(&true)).transpose(),
            _ => Err(encode_node_field_error(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, path, f)),
        }
    }

    fn enum_value(&self, _: ProtocolId, _: &str) -> Result<String, ProtocolIrError> {
        Ok(self.kind.as_ir_name().to_owned())
    }

    fn encode_custom(
        &mut self,
        engine: &ProtocolIrEngine,
        p: ProtocolId,
        rule: &FieldRule,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        let (key, path, collapse) = match &rule.op {
            RuleOp::Content { wire: key, collapse } => (Some(key.as_str()), None, *collapse),
            RuleOp::ContentPath { path, collapse } => (None, Some(path), *collapse),
            _ => return Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, &rule.field)),
        };
        let content = std::mem::take(&mut self.content);
        let raw = engine.encode_content_parts(p, content, collapse, diagnostics, stats)?;
        emit_encoded_field(p, Self::ENCODE_NODE, rule, wire, key, path, Some(raw), stats)
    }

    fn take_extensions(&mut self) -> Extensions {
        std::mem::take(&mut self.extensions)
    }
}

impl EncodeNode for Reasoning {
    const ENCODE_NODE: NodeKind = NodeKind::Reasoning;
    const ENCODE_LABEL: &'static str = "reasoning";

    fn field_present(&self, field: &str) -> bool {
        reasoning_field_present(self, field)
    }

    fn field_raw(&mut self, p: ProtocolId, f: &str, _: &FieldRule, path: bool) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
        if path {
            return Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, f));
        }
        let value = match f {
            "id" => self.id.clone(),
            "encrypted_content" => self.encrypted_content.clone(),
            _ => return Err(encode_node_field_error(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, false, f)),
        };
        value.map(|v| raw_string(&v)).transpose()
    }

    fn encode_custom(
        &mut self,
        engine: &ProtocolIrEngine,
        p: ProtocolId,
        rule: &FieldRule,
        wire: &mut WireObject,
        _: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        match &rule.op {
            RuleOp::TextList {
                wire: key,
                text_key,
                item_type,
            } => {
                let texts = match rule.field.as_str() {
                    "summary" => std::mem::take(&mut self.summary),
                    "content" => std::mem::take(&mut self.content),
                    f => {
                        return Err(invalid_field(
                            p,
                            Direction::Encode,
                            Self::ENCODE_NODE,
                            f,
                            "reasoning text list field is not supported",
                        ))
                    }
                };
                if texts.is_empty() {
                    return Ok(());
                }
                wire.insert_raw(key.clone(), engine.encode_text_list(texts, text_key, item_type.as_deref())?);
                stats.wire_fields_emitted += 1;
                Ok(())
            }
            RuleOp::Rest => {
                if let Some(opaque) = self.opaque.take() {
                    let object = WireObject::parse(opaque.get().as_bytes())?;
                    for (key, raw) in object.into_extensions().into_entries() {
                        wire.insert_raw(key, raw);
                        stats.wire_fields_preserved += 1;
                    }
                }
                Ok(())
            }
            _ => Err(encode_node_unsupported(p, Self::ENCODE_NODE, Self::ENCODE_LABEL, &rule.field)),
        }
    }

    fn take_extensions(&mut self) -> Extensions {
        std::mem::take(&mut self.extensions)
    }
}

macro_rules! decode_string_field_fn {
    ($s:ident, $value:ident, { $($arms:tt)* }) => {
        fn decode_field($s: &mut Self, p: ProtocolId, f: &str, raw: Box<RawValue>, _: bool) -> Result<(), ProtocolIrError> {
            decode_string_fields!(p, Self::NODE, Self::LABEL, f, raw, true, $value, { $($arms)* })
        }
    };
}

trait DecodeNode: Default {
    const NODE: NodeKind;
    const LABEL: &'static str;
    const IGNORE_CONST_WHEN: bool = false;

    fn decode_field(&mut self, protocol: ProtocolId, field: &str, raw: Box<RawValue>, path: bool) -> Result<(), ProtocolIrError>;
    fn decode_enum(&mut self, p: ProtocolId, f: &str, _m: &str) -> Result<(), ProtocolIrError> {
        Err(decode_node_unsupported(p, Self::NODE, Self::LABEL, f))
    }
    fn decode_content(&mut self, p: ProtocolId, f: &str, _: Vec<ContentPart>, _: bool) -> Result<(), ProtocolIrError> {
        Err(decode_node_unsupported(p, Self::NODE, Self::LABEL, f))
    }
    fn decode_content_url(&mut self, p: ProtocolId, f: &str, _: &RawValue) -> Result<(), ProtocolIrError> {
        Err(decode_node_unsupported(p, Self::NODE, Self::LABEL, f))
    }
    fn decode_text_list(&mut self, p: ProtocolId, f: &str, _: Vec<String>) -> Result<(), ProtocolIrError> {
        Err(decode_node_unsupported(p, Self::NODE, Self::LABEL, f))
    }
    fn decode_tool_arguments(&mut self, p: ProtocolId, f: &str, _: Box<RawValue>) -> Result<(), ProtocolIrError> {
        Err(decode_node_unsupported(p, Self::NODE, Self::LABEL, f))
    }
    fn decode_presence_enum(
        &mut self,
        p: ProtocolId,
        f: &str,
        _: &WireObject,
        _: &std::collections::BTreeMap<String, String>,
        _: &str,
    ) -> Result<(), ProtocolIrError> {
        Err(decode_node_unsupported(p, Self::NODE, Self::LABEL, f))
    }
    fn decode_rest(&mut self, p: ProtocolId, f: &str, _: &mut WireObject, _: &mut EngineStats) -> Result<(), ProtocolIrError> {
        Err(decode_node_unsupported(p, Self::NODE, Self::LABEL, f))
    }
    fn extensions_mut(&mut self) -> &mut Extensions;
    fn finish_decode(&mut self, _: ProtocolId, wire: WireObject, stats: &mut EngineStats, _: bool) -> Result<(), ProtocolIrError> {
        absorb_wire_extensions(self.extensions_mut(), wire, stats);
        Ok(())
    }
}

fn decode_node_unsupported(protocol: ProtocolId, node: NodeKind, label: &str, field: &str) -> ProtocolIrError {
    invalid_field(
        protocol,
        Direction::Decode,
        node,
        field,
        format!("{label} encountered unsupported table op"),
    )
}

fn decode_node_field_error(protocol: ProtocolId, node: NodeKind, label: &str, path: bool, field: &str) -> ProtocolIrError {
    let operation = if path {
        format!("{label} path decoder")
    } else {
        format!("{label} decoder")
    };
    invalid_field(protocol, Direction::Decode, node, field, format!("{operation} does not support field"))
}

fn absorb_wire_extensions(extensions: &mut Extensions, wire: WireObject, stats: &mut EngineStats) {
    let entries = wire.into_entries();
    stats.wire_fields_preserved += entries.len();
    for (key, raw) in entries {
        extensions.insert_raw(key, raw);
    }
}

macro_rules! decode_string_fields {
    ($protocol:expr, $node:expr, $label:expr, $field:expr, $raw:expr, $path:expr, $value:ident, {
        $($name:literal => $assign:expr),+ $(,)?
    }) => {{
        match $field {
            $($name => { let $value = parse_string($protocol, Direction::Decode, $node, $field, &$raw)?; $assign })+
            _ => return Err(decode_node_field_error($protocol, $node, $label, false, $field)),
        }
        Ok(())
    }};
}

impl DecodeNode for Message {
    const NODE: NodeKind = NodeKind::Message;
    const LABEL: &'static str = "message";

    decode_string_field_fn!(self, value, {
        "role" => self.role = Role::from_ir_name(&value),
        "name" => self.name = Some(value),
    });

    fn decode_enum(&mut self, p: ProtocolId, f: &str, mapped: &str) -> Result<(), ProtocolIrError> {
        if f != "role" {
            return Err(invalid_field(
                p,
                Direction::Decode,
                Self::NODE,
                f,
                "message enum decoder does not support field",
            ));
        }
        self.role = Role::from_ir_name(mapped);
        Ok(())
    }

    fn decode_content(&mut self, _: ProtocolId, _: &str, content: Vec<ContentPart>, was_null: bool) -> Result<(), ProtocolIrError> {
        self.content_was_null = was_null;
        self.content = content;
        Ok(())
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.extensions
    }
}

impl DecodeNode for ContentPart {
    const NODE: NodeKind = NodeKind::ContentPart;
    const LABEL: &'static str = "content part";
    const IGNORE_CONST_WHEN: bool = true;

    fn decode_field(&mut self, p: ProtocolId, f: &str, raw: Box<RawValue>, _: bool) -> Result<(), ProtocolIrError> {
        let value = parse_string(p, Direction::Decode, Self::NODE, f, &raw)?;
        match f {
            "text" => self.text = Some(value),
            "url" => self.url = Some(value),
            "data" => self.data = Some(value),
            "media_type" => self.media_type = Some(value),
            _ => return Err(decode_node_field_error(p, Self::NODE, Self::LABEL, false, f)),
        }
        Ok(())
    }

    fn decode_enum(&mut self, _: ProtocolId, _: &str, mapped: &str) -> Result<(), ProtocolIrError> {
        self.kind = ContentPartKind::from_ir_name(mapped);
        Ok(())
    }

    fn decode_content_url(&mut self, p: ProtocolId, _: &str, raw: &RawValue) -> Result<(), ProtocolIrError> {
        let value = parse_string(p, Direction::Decode, Self::NODE, "url", raw)?;
        if let Some((media_type, data)) = parse_data_uri(&value) {
            self.media_type = media_type;
            self.data = Some(data);
        } else {
            self.url = Some(value);
        }
        Ok(())
    }

    fn decode_presence_enum(
        &mut self,
        _: ProtocolId,
        _: &str,
        wire: &WireObject,
        values: &std::collections::BTreeMap<String, String>,
        default: &str,
    ) -> Result<(), ProtocolIrError> {
        let kind = values
            .iter()
            .find_map(|(k, v)| wire.contains_key(k).then_some(v.as_str()))
            .unwrap_or(default);
        self.kind = ContentPartKind::from_ir_name(kind);
        Ok(())
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.extensions
    }
}

impl DecodeNode for ToolDeclaration {
    const NODE: NodeKind = NodeKind::ToolDeclaration;
    const LABEL: &'static str = "tool declaration";

    decode_string_field_fn!(self, value, {
        "kind" => self.kind = ToolKind::from_ir_name(&value),
        "name" => self.name = Some(value),
        "description" => self.description = Some(value),
    });

    fn decode_rest(&mut self, _: ProtocolId, _: &str, _: &mut WireObject, _: &mut EngineStats) -> Result<(), ProtocolIrError> {
        Ok(())
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.extensions
    }

    fn finish_decode(&mut self, _: ProtocolId, wire: WireObject, stats: &mut EngineStats, rest_seen: bool) -> Result<(), ProtocolIrError> {
        if !rest_seen {
            absorb_wire_extensions(&mut self.extensions, wire, stats);
            return Ok(());
        }
        let entries = wire.into_entries();
        stats.wire_fields_preserved += entries.len();
        if !entries.is_empty() {
            self.payload = Some(raw_from_serialize(&WireObject::from_entries(entries))?);
        }
        Ok(())
    }
}

impl DecodeNode for ToolCall {
    const NODE: NodeKind = NodeKind::ToolCall;
    const LABEL: &'static str = "tool call";

    fn decode_field(&mut self, p: ProtocolId, f: &str, raw: Box<RawValue>, path: bool) -> Result<(), ProtocolIrError> {
        if f == "arguments" {
            self.arguments = Some(if path { normalize_tool_arguments_decode(raw) } else { raw });
            return Ok(());
        }
        decode_string_fields!(p, Self::NODE, Self::LABEL, f, raw, path, value, {
            "id" => self.id = value,
            "name" => self.name = value,
            "namespace" => self.namespace = Some(value),
        })
    }

    fn decode_enum(&mut self, _: ProtocolId, f: &str, mapped: &str) -> Result<(), ProtocolIrError> {
        if f == "kind" {
            self.kind = ToolKind::from_ir_name(mapped);
        }
        Ok(())
    }

    fn decode_tool_arguments(&mut self, _: ProtocolId, _: &str, raw: Box<RawValue>) -> Result<(), ProtocolIrError> {
        self.arguments = Some(normalize_tool_arguments_decode(raw));
        Ok(())
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.extensions
    }
}

impl DecodeNode for ToolResult {
    const NODE: NodeKind = NodeKind::ToolResult;
    const LABEL: &'static str = "tool result";

    fn decode_field(&mut self, p: ProtocolId, f: &str, raw: Box<RawValue>, _path: bool) -> Result<(), ProtocolIrError> {
        match f {
            "is_error" => {
                self.is_error = parse_bool(p, Direction::Decode, Self::NODE, f, &raw)?;
                Ok(())
            }
            _ => decode_string_fields!(p, Self::NODE, Self::LABEL, f, raw, _path, value, {
                "call_id" => self.call_id = value,
                "name" => self.name = Some(value),
            }),
        }
    }

    fn decode_enum(&mut self, _: ProtocolId, f: &str, mapped: &str) -> Result<(), ProtocolIrError> {
        if f == "kind" {
            self.kind = ToolKind::from_ir_name(mapped);
        }
        Ok(())
    }

    fn decode_content(&mut self, _: ProtocolId, _: &str, content: Vec<ContentPart>, _: bool) -> Result<(), ProtocolIrError> {
        self.content = content;
        Ok(())
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.extensions
    }
}

impl DecodeNode for Reasoning {
    const NODE: NodeKind = NodeKind::Reasoning;
    const LABEL: &'static str = "reasoning";

    decode_string_field_fn!(self, value, {
        "id" => self.id = Some(value),
        "encrypted_content" => self.encrypted_content = Some(value),
    });

    fn decode_text_list(&mut self, p: ProtocolId, f: &str, texts: Vec<String>) -> Result<(), ProtocolIrError> {
        match f {
            "summary" => self.summary = texts,
            "content" => self.content = texts,
            _ => {
                return Err(invalid_field(
                    p,
                    Direction::Decode,
                    Self::NODE,
                    f,
                    "reasoning text list field is not supported",
                ))
            }
        }
        Ok(())
    }

    fn decode_rest(&mut self, _: ProtocolId, _: &str, wire: &mut WireObject, stats: &mut EngineStats) -> Result<(), ProtocolIrError> {
        let remaining = std::mem::take(wire).into_extensions();
        if remaining.is_empty() {
            return Ok(());
        }
        stats.wire_fields_preserved += remaining.len();
        self.opaque = Some(raw_from_serialize(&WireObject::from_entries(remaining.into_entries()))?);
        Ok(())
    }

    fn extensions_mut(&mut self) -> &mut Extensions {
        &mut self.extensions
    }
}

fn split_stream_path(path: &str) -> Result<Vec<String>, ProtocolIrError> {
    let segments: Vec<String> = path.split('.').filter(|segment| !segment.is_empty()).map(str::to_owned).collect();
    if segments.is_empty() {
        return Err(ProtocolIrError::Schema("stream event path must not be empty".to_owned()));
    }
    Ok(segments)
}

fn take_opt_path(wire: &mut WireObject, path: Option<&str>, stats: &mut EngineStats) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let segments = split_stream_path(path)?;
    take_stream_path(wire, &segments, stats)
}

fn take_stream_path(wire: &mut WireObject, path: &[String], stats: &mut EngineStats) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    if path.is_empty() {
        return Ok(None);
    }
    if path.len() == 1 {
        let value = wire.take(&path[0]);
        if value.is_some() {
            stats.wire_fields_consumed += 1;
        }
        return Ok(value);
    }
    let Some(parent_raw) = wire.take(&path[0]) else {
        return Ok(None);
    };
    let mut node = parse_path_node(&parent_raw)?;
    let Some(value) = take_stream_path_in_node(&mut node, &path[1..], stats)? else {
        wire.insert_raw(path[0].clone(), parent_raw);
        return Ok(None);
    };
    if !stream_path_node_empty(&node) {
        wire.insert_raw(path[0].clone(), path_node_to_raw(node)?);
    }
    Ok(Some(value))
}

fn take_stream_path_in_node(node: &mut PathNode, path: &[String], stats: &mut EngineStats) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    if path.is_empty() {
        return Ok(None);
    }
    match node {
        PathNode::Object(object) => {
            if path.len() == 1 {
                let value = object.take(&path[0]);
                if value.is_some() {
                    stats.wire_fields_consumed += 1;
                }
                return Ok(value);
            }
            let Some(child_raw) = object.take(&path[0]) else {
                return Ok(None);
            };
            let mut child = parse_path_node(&child_raw)?;
            let Some(value) = take_stream_path_in_node(&mut child, &path[1..], stats)? else {
                object.insert_raw(path[0].clone(), child_raw);
                return Ok(None);
            };
            if !stream_path_node_empty(&child) {
                object.insert_raw(path[0].clone(), path_node_to_raw(child)?);
            }
            Ok(Some(value))
        }
        PathNode::Array(array) => {
            let index = path[0]
                .parse::<usize>()
                .map_err(|_| ProtocolIrError::Schema(format!("array path segment {} is not an index", path[0])))?;
            let Some(slot) = array.get_mut(index) else {
                return Ok(None);
            };
            if path.len() == 1 {
                let old = std::mem::replace(slot, null_raw()?);
                stats.wire_fields_consumed += 1;
                return Ok(Some(old));
            }
            let replaced_null = null_raw()?;
            let child_raw = std::mem::replace(slot, replaced_null.clone());
            let mut child = parse_path_node(&child_raw)?;
            let Some(value) = take_stream_path_in_node(&mut child, &path[1..], stats)? else {
                *slot = child_raw;
                return Ok(None);
            };
            if !stream_path_node_empty(&child) {
                *slot = path_node_to_raw(child)?;
            }
            Ok(Some(value))
        }
    }
}

fn stream_path_node_empty(node: &PathNode) -> bool {
    match node {
        PathNode::Object(object) => object.is_empty(),
        PathNode::Array(array) => array.iter().all(|item| matches!(item.get().trim(), "null" | "{}" | "[]")),
    }
}

fn peek_stream_optional_string(protocol: ProtocolId, wire: &WireObject, path: Option<&str>, field: &str) -> Result<Option<String>, ProtocolIrError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let Some(raw) = read_path_raw(wire, &split_stream_path(path)?)? else {
        return Ok(None);
    };
    if raw.get().trim() == "null" {
        return Ok(None);
    }
    Ok(Some(parse_string(protocol, Direction::Decode, NodeKind::StreamEvent, field, &raw)?))
}

fn take_opt_str(
    protocol: ProtocolId,
    wire: &mut WireObject,
    path: Option<&str>,
    field: &str,
    stats: &mut EngineStats,
) -> Result<Option<String>, ProtocolIrError> {
    let Some(raw) = take_opt_path(wire, path, stats)? else {
        return Ok(None);
    };
    if raw.get().trim() == "null" {
        return Ok(None);
    }
    Ok(Some(parse_string(protocol, Direction::Decode, NodeKind::StreamEvent, field, &raw)?))
}

fn take_idx(
    protocol: ProtocolId,
    wire: &mut WireObject,
    path: Option<&str>,
    default: usize,
    field: &str,
    stats: &mut EngineStats,
) -> Result<usize, ProtocolIrError> {
    let Some(raw) = take_opt_path(wire, path, stats)? else {
        return Ok(default);
    };
    if raw.get().trim() == "null" {
        return Ok(default);
    }
    let value = parse_u64(protocol, Direction::Decode, NodeKind::StreamEvent, field, &raw)?;
    usize::try_from(value).map_err(|_| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction: Direction::Decode,
        node: NodeKind::StreamEvent,
        field: field.to_owned(),
        message: "index does not fit usize".to_owned(),
    })
}

fn put_str(wire: &mut WireObject, path: Option<&str>, value: Option<&str>, stats: &mut EngineStats) -> Result<(), ProtocolIrError> {
    put_stream_json(wire, path, value, stats)
}

fn put_idx(wire: &mut WireObject, path: Option<&str>, value: usize, enabled: bool, stats: &mut EngineStats) -> Result<(), ProtocolIrError> {
    put_stream_json(wire, path, enabled.then_some(&value), stats)
}

fn put_stream_json<T: serde::Serialize + ?Sized>(
    wire: &mut WireObject,
    path: Option<&str>,
    value: Option<&T>,
    stats: &mut EngineStats,
) -> Result<(), ProtocolIrError> {
    let (Some(path), Some(value)) = (path, value) else {
        return Ok(());
    };
    put_path(wire, path, raw_from_serialize(value)?, stats)
}

fn put_path(wire: &mut WireObject, path: &str, value: Box<RawValue>, stats: &mut EngineStats) -> Result<(), ProtocolIrError> {
    let segments = split_stream_path(path)?;
    insert_path_raw(wire, &segments, value)?;
    stats.wire_fields_emitted += 1;
    Ok(())
}

fn collect_unmapped_stream_diagnostics(
    protocol: ProtocolId,
    variant: &StreamEventVariant,
    event: &StreamEvent,
    diagnostics: &mut Vec<ConversionDiagnostic>,
) {
    let mut drop_if_unmapped = |field: &str, present: bool, mapped: bool| {
        if present && !mapped {
            diagnostics.push(ConversionDiagnostic::new(
                protocol,
                Direction::Encode,
                NodeKind::StreamEvent,
                field,
                DiagnosticKind::DroppedOnEncode,
                "stream event field has no wire mapping in the target protocol adapter",
            ));
        }
    };
    match event {
        StreamEvent::ResponseStarted { id, model } => {
            drop_if_unmapped("id", id.is_some(), variant.id.is_some());
            drop_if_unmapped("model", model.is_some(), variant.model.is_some());
        }
        StreamEvent::ContentDelta { index, part_index, delta } => {
            drop_if_unmapped("index", *index != variant.default_index.unwrap_or(0), variant.index.is_some());
            drop_if_unmapped(
                "part_index",
                *part_index != variant.default_part_index.unwrap_or(0),
                variant.part_index.is_some(),
            );
            drop_if_unmapped("delta", !delta.is_empty(), variant.delta.is_some());
        }
        StreamEvent::ReasoningDelta { index, delta } => {
            drop_if_unmapped("index", *index != variant.default_index.unwrap_or(0), variant.index.is_some());
            drop_if_unmapped("delta", !delta.is_empty(), variant.delta.is_some());
        }
        StreamEvent::ToolCallDelta {
            index,
            call_id,
            name,
            arguments_delta,
        } => {
            drop_if_unmapped("index", *index != variant.default_index.unwrap_or(0), variant.index.is_some());
            drop_if_unmapped("call_id", call_id.is_some(), variant.call_id.is_some());
            drop_if_unmapped("name", name.is_some(), variant.name.is_some());
            drop_if_unmapped("arguments_delta", !arguments_delta.is_empty(), variant.arguments_delta.is_some());
        }
        StreamEvent::Usage { usage } => {
            drop_if_unmapped("usage", !usage_is_empty(usage), variant.usage.is_some());
        }
        StreamEvent::ResponseCompleted { response } => {
            if variant.response.is_some() {
                return;
            }
            drop_if_unmapped("id", response.id.is_some(), variant.id.is_some());
            drop_if_unmapped("model", response.model.is_some(), variant.model.is_some());
            drop_if_unmapped("finish", response.finish.is_some(), variant.finish.is_some());
            drop_if_unmapped("usage", response.usage.is_some(), variant.usage.is_some());
        }
        StreamEvent::Error { code, message, error_type } => {
            drop_if_unmapped("code", code.is_some(), variant.code.is_some());
            drop_if_unmapped("message", !message.is_empty(), variant.message.is_some());
            drop_if_unmapped("error_type", error_type.is_some(), variant.error_type.is_some());
        }
        StreamEvent::ItemAdded { index, .. } | StreamEvent::ItemDone { index, .. } => {
            drop_if_unmapped("index", *index != variant.default_index.unwrap_or(0), variant.index.is_some());
        }
        StreamEvent::Extension { .. } => {}
    }
}

fn usage_is_empty(usage: &Usage) -> bool {
    usage.input_tokens.is_none()
        && usage.output_tokens.is_none()
        && usage.total_tokens.is_none()
        && usage.reasoning_tokens.is_none()
        && usage.cached_input_tokens.is_none()
        && usage.extensions.is_empty()
}

fn stream_event_kind(event: &StreamEvent) -> &'static str {
    match event {
        StreamEvent::ResponseStarted { .. } => "response_started",
        StreamEvent::ItemAdded { .. } => "item_added",
        StreamEvent::ContentDelta { .. } => "content_delta",
        StreamEvent::ToolCallDelta { .. } => "tool_call_delta",
        StreamEvent::ReasoningDelta { .. } => "reasoning_delta",
        StreamEvent::ItemDone { .. } => "item_done",
        StreamEvent::Usage { .. } => "usage",
        StreamEvent::ResponseCompleted { .. } => "response_completed",
        StreamEvent::Error { .. } => "error",
        StreamEvent::Extension { .. } => "extension",
    }
}

fn decode_stream_finish(
    protocol: ProtocolId,
    field: &str,
    raw: &RawValue,
    values: &std::collections::BTreeMap<String, String>,
) -> Result<String, ProtocolIrError> {
    let wire = parse_string(protocol, Direction::Decode, NodeKind::StreamEvent, field, raw)?;
    Ok(values.get(&wire).cloned().unwrap_or(wire))
}

fn encode_stream_finish(
    protocol: ProtocolId,
    ir_value: &str,
    values: &std::collections::BTreeMap<String, String>,
) -> Result<String, ProtocolIrError> {
    if values.is_empty() {
        return Ok(ir_value.to_owned());
    }
    values
        .iter()
        .find(|(_, target)| target.as_str() == ir_value)
        .map(|(wire, _)| wire.clone())
        .ok_or_else(|| ProtocolIrError::InvalidFieldValue {
            protocol,
            direction: Direction::Encode,
            node: NodeKind::StreamEvent,
            field: "finish".to_owned(),
            message: format!("IR finish value {ir_value} has no stream event wire mapping"),
        })
}

fn merge_engine_stats(target: &mut EngineStats, delta: &EngineStats) {
    target.wire_fields_consumed += delta.wire_fields_consumed;
    target.wire_fields_preserved += delta.wire_fields_preserved;
    target.nested_objects_decoded += delta.nested_objects_decoded;
    target.nested_objects_encoded += delta.nested_objects_encoded;
    target.wire_fields_emitted += delta.wire_fields_emitted;
    target.hooks_called += delta.hooks_called;
    target.raw_value_clones += delta.raw_value_clones;
    target.deep_value_copies += delta.deep_value_copies;
}

fn merge_stream_extension_field(wire: &mut WireObject, key: String, raw: Box<RawValue>, stats: &mut EngineStats) -> Result<(), ProtocolIrError> {
    if let Some(existing) = wire.take(&key) {
        let merged = merge_raw_value(existing, raw)?;
        wire.insert_raw(key, merged);
    } else {
        wire.insert_raw(key, raw);
    }
    stats.wire_fields_preserved += 1;
    Ok(())
}

#[allow(clippy::boxed_local)]
fn merge_raw_value(existing: Box<RawValue>, extension: Box<RawValue>) -> Result<Box<RawValue>, ProtocolIrError> {
    let ext = extension.get().trim();
    if matches!(ext, "null" | "{}" | "[]") {
        return Ok(existing);
    }
    let base = existing.get().trim();
    if base.starts_with('{') && ext.starts_with('{') {
        let mut target = WireObject::parse(existing.get().as_bytes())?;
        let ext = WireObject::parse(extension.get().as_bytes())?;
        merge_wire_objects(&mut target, ext)?;
        return raw_from_serialize(&target);
    }
    if base.starts_with('[') && ext.starts_with('[') {
        let mut target: Vec<Box<RawValue>> = serde_json::from_str(existing.get())?;
        let ext: Vec<Box<RawValue>> = serde_json::from_str(extension.get())?;
        for (index, item) in ext.into_iter().enumerate() {
            if matches!(item.get().trim(), "null" | "{}" | "[]") {
                continue;
            }
            if index < target.len() {
                let old = std::mem::replace(&mut target[index], null_raw()?);
                target[index] = merge_raw_value(old, item)?;
            } else {
                target.push(item);
            }
        }
        return raw_from_serialize(&target);
    }
    Ok(existing)
}

fn merge_wire_objects(target: &mut WireObject, extension: WireObject) -> Result<(), ProtocolIrError> {
    for (key, raw) in extension.into_entries() {
        if let Some(existing) = target.take(&key) {
            let merged = merge_raw_value(existing, raw)?;
            target.insert_raw(key, merged);
        } else {
            target.insert_raw(key, raw);
        }
    }
    Ok(())
}

enum PathNode {
    Object(WireObject),
    Array(Vec<Box<RawValue>>),
}

fn parse_path_node(raw: &RawValue) -> Result<PathNode, ProtocolIrError> {
    let trimmed = raw.get().trim_start();
    if trimmed.starts_with('[') {
        Ok(PathNode::Array(serde_json::from_str(raw.get())?))
    } else if trimmed.starts_with('{') {
        Ok(PathNode::Object(WireObject::parse(raw.get().as_bytes())?))
    } else {
        Err(ProtocolIrError::Schema(format!(
            "path traversal expected object or array, found {trimmed}"
        )))
    }
}

fn path_node_to_raw(node: PathNode) -> Result<Box<RawValue>, ProtocolIrError> {
    match node {
        PathNode::Object(object) => raw_from_serialize(&object),
        PathNode::Array(array) => raw_from_serialize(&array),
    }
}

fn null_raw() -> Result<Box<RawValue>, ProtocolIrError> {
    Ok(serde_json::from_str("null")?)
}

fn take_path(wire: &mut WireObject, path: &[String], stats: &mut EngineStats) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    if path.is_empty() {
        return Ok(None);
    }
    if path.len() == 1 {
        let value = wire.take(&path[0]);
        if value.is_some() {
            stats.wire_fields_consumed += 1;
        }
        return Ok(value);
    }
    let Some(parent_raw) = wire.take(&path[0]) else {
        return Ok(None);
    };
    let mut parent = WireObject::parse(parent_raw.get().as_bytes())?;
    let value = take_path(&mut parent, &path[1..], stats)?;
    if value.is_none() {
        wire.insert_raw(path[0].clone(), parent_raw);
        return Ok(None);
    }
    if !parent.is_empty() {
        wire.insert_raw(path[0].clone(), raw_from_serialize(&parent)?);
    }
    Ok(value)
}

fn read_path_raw(wire: &WireObject, path: &[String]) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    if path.is_empty() {
        return Ok(None);
    }
    let Some(first_raw) = wire.get(&path[0]) else {
        return Ok(None);
    };
    if path.len() == 1 {
        return Ok(Some(serde_json::from_str(first_raw.get())?));
    }
    let node = parse_path_node(first_raw)?;
    read_path_in_node(&node, &path[1..])
}

fn read_path_in_node(node: &PathNode, path: &[String]) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    if path.is_empty() {
        return Ok(None);
    }
    let segment = &path[0];
    match node {
        PathNode::Object(object) => {
            let Some(raw) = object.get(segment) else {
                return Ok(None);
            };
            if path.len() == 1 {
                return Ok(Some(serde_json::from_str(raw.get())?));
            }
            let child = parse_path_node(raw)?;
            read_path_in_node(&child, &path[1..])
        }
        PathNode::Array(array) => {
            let index = segment
                .parse::<usize>()
                .map_err(|_| ProtocolIrError::Schema(format!("array path segment {segment} is not an index")))?;
            let Some(raw) = array.get(index) else {
                return Ok(None);
            };
            if path.len() == 1 {
                return Ok(Some(serde_json::from_str(raw.get())?));
            }
            let child = parse_path_node(raw)?;
            read_path_in_node(&child, &path[1..])
        }
    }
}

fn insert_path_raw(wire: &mut WireObject, path: &[String], value: Box<RawValue>) -> Result<(), ProtocolIrError> {
    if path.is_empty() {
        return Err(ProtocolIrError::Schema("cannot insert value at empty path".to_owned()));
    }
    if path.len() == 1 {
        wire.insert_raw(path[0].clone(), value);
        return Ok(());
    }
    let mut child = match wire.take(&path[0]) {
        Some(raw) if raw.get().trim() != "null" => parse_path_node(&raw)?,
        _ => {
            if path[1].parse::<usize>().is_ok() {
                PathNode::Array(Vec::new())
            } else {
                PathNode::Object(WireObject::default())
            }
        }
    };
    insert_path_in_node(&mut child, &path[1..], value)?;
    wire.insert_raw(path[0].clone(), path_node_to_raw(child)?);
    Ok(())
}

fn insert_path_in_node(node: &mut PathNode, path: &[String], value: Box<RawValue>) -> Result<(), ProtocolIrError> {
    if path.is_empty() {
        return Err(ProtocolIrError::Schema("cannot insert value at empty nested path".to_owned()));
    }
    let segment = &path[0];
    if path.len() == 1 {
        match node {
            PathNode::Object(object) => {
                object.insert_raw(segment.clone(), value);
                return Ok(());
            }
            PathNode::Array(array) => {
                let index = segment
                    .parse::<usize>()
                    .map_err(|_| ProtocolIrError::Schema(format!("array path segment {segment} is not an index")))?;
                while array.len() <= index {
                    array.push(null_raw()?);
                }
                array[index] = value;
                return Ok(());
            }
        }
    }
    match node {
        PathNode::Object(object) => {
            let existing = object.take(segment);
            let mut child = match existing {
                Some(raw) if raw.get().trim() != "null" => parse_path_node(&raw)?,
                _ => {
                    if path[1].parse::<usize>().is_ok() {
                        PathNode::Array(Vec::new())
                    } else {
                        PathNode::Object(WireObject::default())
                    }
                }
            };
            insert_path_in_node(&mut child, &path[1..], value)?;
            object.insert_raw(segment.clone(), path_node_to_raw(child)?);
            Ok(())
        }
        PathNode::Array(array) => {
            let index = segment
                .parse::<usize>()
                .map_err(|_| ProtocolIrError::Schema(format!("array path segment {segment} is not an index")))?;
            while array.len() <= index {
                array.push(null_raw()?);
            }
            let mut child = if array[index].get().trim() == "null" {
                if path[1].parse::<usize>().is_ok() {
                    PathNode::Array(Vec::new())
                } else {
                    PathNode::Object(WireObject::default())
                }
            } else {
                parse_path_node(&array[index])?
            };
            insert_path_in_node(&mut child, &path[1..], value)?;
            array[index] = path_node_to_raw(child)?;
            Ok(())
        }
    }
}

fn merge_extension_field(wire: &mut WireObject, key: String, raw: Box<RawValue>) -> Result<(), ProtocolIrError> {
    if let Some(existing) = wire.take(&key) {
        let merged = merge_extension_raw(&existing, raw)?;
        wire.insert_raw(key, merged);
    } else {
        wire.insert_raw(key, raw);
    }
    Ok(())
}

fn merge_extension_raw(existing: &RawValue, extension: Box<RawValue>) -> Result<Box<RawValue>, ProtocolIrError> {
    let base = existing.get().trim();
    let ext = extension.get().trim();
    if base.starts_with('{') && ext.starts_with('{') {
        let mut target = WireObject::parse(existing.get().as_bytes())?;
        for (extra_key, extra_raw) in WireObject::parse(extension.get().as_bytes())?.into_extensions().into_entries() {
            if let Some(previous) = target.take(&extra_key) {
                let merged = merge_extension_raw(&previous, extra_raw)?;
                target.insert_raw(extra_key, merged);
            } else {
                target.insert_raw(extra_key, extra_raw);
            }
        }
        return raw_from_serialize(&target);
    }
    Ok(extension)
}

fn item_node_kind(item: &Item) -> Option<NodeKind> {
    match item {
        Item::Message(_) => Some(NodeKind::Message),
        Item::ToolCall(_) => Some(NodeKind::ToolCall),
        Item::ToolResult(_) => Some(NodeKind::ToolResult),
        Item::Reasoning(_) => Some(NodeKind::Reasoning),
        Item::Opaque { .. } => None,
    }
}

fn find_content_parent(variants: &std::collections::BTreeMap<String, ItemVariantSpec>, node: NodeKind) -> Option<(&str, &ContentEmbeddedSpec)> {
    variants.iter().find_map(|(key, spec)| {
        spec.content_embedded
            .iter()
            .find(|content| {
                content.variants.values().any(|variant| *variant == node) || content.presence_variants.values().any(|variant| *variant == node)
            })
            .map(|content| (key.as_str(), content))
    })
}

fn item_matches_node(item: &Item, node: NodeKind) -> bool {
    matches!(
        (item, node),
        (Item::Message(_), NodeKind::Message)
            | (Item::ToolCall(_), NodeKind::ToolCall)
            | (Item::ToolResult(_), NodeKind::ToolResult)
            | (Item::Reasoning(_), NodeKind::Reasoning)
    )
}

fn item_node_label(item: &Item) -> &'static str {
    match item {
        Item::Message(_) => "message",
        Item::ToolCall(_) => "tool_call",
        Item::ToolResult(_) => "tool_result",
        Item::Reasoning(_) => "reasoning",
        Item::Opaque { .. } => "opaque",
    }
}

fn message_field_present(message: &Message, field: &str) -> bool {
    match field {
        "role" => true,
        "content" => !message.content.is_empty(),
        "name" => message.name.is_some(),
        _ => false,
    }
}

fn content_part_field_present(part: &ContentPart, field: &str) -> bool {
    match field {
        "kind" => true,
        "text" => part.text.is_some(),
        "url" => part.url.is_some(),
        "data" => part.data.is_some(),
        "media_type" => part.media_type.is_some(),
        _ => false,
    }
}

fn tool_declaration_field_present(declaration: &ToolDeclaration, field: &str) -> bool {
    match field {
        "kind" => true,
        "name" => declaration.name.is_some(),
        "description" => declaration.description.is_some(),
        "payload" => declaration.payload.is_some(),
        _ => false,
    }
}

fn tool_call_field_present(call: &ToolCall, field: &str) -> bool {
    match field {
        "kind" => true,
        "id" => !call.id.is_empty(),
        "name" => !call.name.is_empty(),
        "namespace" => call.namespace.is_some(),
        "arguments" => call.arguments.is_some(),
        _ => false,
    }
}

fn tool_result_field_present(result: &ToolResult, field: &str) -> bool {
    match field {
        "kind" => true,
        "call_id" => !result.call_id.is_empty(),
        "name" => result.name.is_some(),
        "content" => !result.content.is_empty(),
        "is_error" => result.is_error,
        _ => false,
    }
}

fn reasoning_field_present(reasoning: &Reasoning, field: &str) -> bool {
    match field {
        "id" => reasoning.id.is_some(),
        "summary" => !reasoning.summary.is_empty(),
        "content" => !reasoning.content.is_empty(),
        "encrypted_content" => reasoning.encrypted_content.is_some(),
        "opaque" => reasoning.opaque.is_some(),
        _ => false,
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

fn missing_required(protocol: ProtocolId, direction: Direction, node: NodeKind, rule: &FieldRule) -> ProtocolIrError {
    let _ = rule;
    ProtocolIrError::MissingRequiredField {
        protocol,
        direction,
        node,
        field: rule.field.clone(),
    }
}

fn merge_remaining_extensions(extensions: &mut Extensions, remaining: WireObject, stats: &mut EngineStats) {
    let count = remaining.len();
    stats.wire_fields_preserved += count;
    for (key, value) in remaining.into_extensions().into_entries() {
        extensions.insert_raw(key, value);
    }
}

fn parse_data_uri(value: &str) -> Option<(Option<String>, String)> {
    let rest = value.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let lowered = meta.to_ascii_lowercase();
    let media = lowered.strip_suffix(";base64")?;
    let media_type = if media.is_empty() { None } else { Some(media.to_owned()) };
    Some((media_type, payload.to_owned()))
}

fn normalize_tool_arguments_decode(raw: Box<RawValue>) -> Box<RawValue> {
    let trimmed = raw.get().trim_start();
    if !trimmed.starts_with('"') {
        return raw;
    }
    let Ok(text) = serde_json::from_str::<String>(raw.get()) else {
        return raw;
    };
    serde_json::from_str::<Box<RawValue>>(&text).unwrap_or(raw)
}

fn encode_tool_arguments(
    raw: Box<RawValue>,
    wire_shape: ToolArgumentsWire,
    malformed_wrapper_field: Option<&str>,
) -> Result<Box<RawValue>, ProtocolIrError> {
    let is_string = raw.get().trim_start().starts_with('"');
    match wire_shape {
        ToolArgumentsWire::JsonString => {
            if is_string {
                Ok(raw)
            } else {
                raw_string(raw.get())
            }
        }
        ToolArgumentsWire::JsonValue => {
            if !is_string {
                return Ok(raw);
            }
            let Ok(text) = serde_json::from_str::<String>(raw.get()) else {
                return Ok(raw);
            };
            if let Ok(parsed) = serde_json::from_str::<Box<RawValue>>(&text) {
                return Ok(parsed);
            }
            let Some(field) = malformed_wrapper_field else {
                return Ok(raw);
            };
            let mut wire = WireObject::default();
            wire.insert_raw(field.to_owned(), raw);
            raw_from_serialize(&wire)
        }
    }
}

fn raw_string(value: &str) -> Result<Box<RawValue>, ProtocolIrError> {
    Ok(serde_json::value::to_raw_value(&value)?)
}

fn raw_from_serialize<T: serde::Serialize + ?Sized>(value: &T) -> Result<Box<RawValue>, ProtocolIrError> {
    Ok(serde_json::value::to_raw_value(value)?)
}

fn parse_optional_string(raw: &RawValue) -> Option<String> {
    if let Ok(value) = serde_json::from_str::<String>(raw.get()) {
        return Some(value);
    }
    match raw.get().trim() {
        "true" => Some("true".to_owned()),
        "false" => Some("false".to_owned()),
        _ => None,
    }
}

fn push_diagnostic(
    diagnostics: &mut Vec<ConversionDiagnostic>,
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    kind: DiagnosticKind,
    reason: &str,
) {
    diagnostics.push(ConversionDiagnostic::new(protocol, direction, node, field, kind, reason));
}

fn invalid_field(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, message: impl Into<String>) -> ProtocolIrError {
    ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: message.into(),
    }
}

fn parse_scalar<T: DeserializeOwned>(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
    expected: &str,
) -> Result<T, ProtocolIrError> {
    serde_json::from_str::<T>(raw.get()).map_err(|error| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: format!("expected {expected}: {error}"),
    })
}

fn parse_string(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, raw: &RawValue) -> Result<String, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "string")
}

fn parse_bool(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, raw: &RawValue) -> Result<bool, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "bool")
}

fn parse_u32(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, raw: &RawValue) -> Result<u32, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "u32")
}

fn parse_u64(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, raw: &RawValue) -> Result<u64, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "u64")
}

fn parse_i64(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, raw: &RawValue) -> Result<i64, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "i64")
}

fn parse_f64(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, raw: &RawValue) -> Result<f64, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "number")
}

fn parse_string_vec(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, raw: &RawValue) -> Result<Vec<String>, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "string array")
}

enum ScalarTarget<'a> {
    Sampling(&'a mut Sampling),
    Usage(&'a mut Usage),
}

fn apply_scalar_value(protocol: ProtocolId, field: &str, raw: Box<RawValue>, target: ScalarTarget<'_>) -> Result<(), ProtocolIrError> {
    let direction = Direction::Decode;
    match target {
        ScalarTarget::Sampling(value) => {
            let node = NodeKind::Sampling;
            match field {
                "temperature" => value.temperature = Some(parse_f64(protocol, direction, node, field, &raw)?),
                "top_p" => value.top_p = Some(parse_f64(protocol, direction, node, field, &raw)?),
                "top_k" => value.top_k = Some(parse_u32(protocol, direction, node, field, &raw)?),
                "max_output_tokens" => value.max_output_tokens = Some(parse_u32(protocol, direction, node, field, &raw)?),
                "stop" => value.stop = parse_string_vec(protocol, direction, node, field, &raw)?,
                "seed" => value.seed = Some(parse_i64(protocol, direction, node, field, &raw)?),
                _ => return Err(invalid_field(protocol, direction, node, field, "typed sampling field decoder is not implemented")),
            }
        }
        ScalarTarget::Usage(value) => {
            let node = NodeKind::Usage;
            match field {
                "input_tokens" => value.input_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?),
                "output_tokens" => value.output_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?),
                "total_tokens" => value.total_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?),
                "reasoning_tokens" => value.reasoning_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?),
                "cached_input_tokens" => value.cached_input_tokens = Some(parse_u64(protocol, direction, node, field, &raw)?),
                _ => return Err(invalid_field(protocol, direction, node, field, "typed usage field decoder is not implemented")),
            }
        }
    }
    Ok(())
}

fn encode_sampling_value(protocol: ProtocolId, field: &str, value: &Sampling) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let direction = Direction::Encode;
    let node = NodeKind::Sampling;
    let raw = match field {
        "temperature" => value.temperature.map(|item| raw_from_serialize(&item)).transpose()?,
        "top_p" => value.top_p.map(|item| raw_from_serialize(&item)).transpose()?,
        "top_k" => value.top_k.map(|item| raw_from_serialize(&item)).transpose()?,
        "max_output_tokens" => value.max_output_tokens.map(|item| raw_from_serialize(&item)).transpose()?,
        "stop" => {
            if value.stop.is_empty() {
                None
            } else {
                Some(raw_from_serialize(&value.stop)?)
            }
        }
        "seed" => value.seed.map(|item| raw_from_serialize(&item)).transpose()?,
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

fn encode_usage_value(protocol: ProtocolId, field: &str, value: &Usage) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let count = match field {
        "input_tokens" => value.input_tokens,
        "output_tokens" => value.output_tokens,
        "total_tokens" => value.total_tokens,
        "reasoning_tokens" => value.reasoning_tokens,
        "cached_input_tokens" => value.cached_input_tokens,
        _ => {
            return Err(typed_field_not_implemented(
                protocol,
                Direction::Encode,
                NodeKind::Usage,
                field,
                "typed usage field encoder is not implemented",
            ));
        }
    };
    optional_raw(count)
}

fn tool_choice_mode_from_wire(shape: ToolChoiceShape, value: &str) -> ToolChoiceMode {
    match shape {
        ToolChoiceShape::Anthropic => match value {
            "auto" => ToolChoiceMode::Auto,
            "none" => ToolChoiceMode::None,
            "any" => ToolChoiceMode::Required,
            "tool" => ToolChoiceMode::Named,
            other => ToolChoiceMode::Other(other.to_owned()),
        },
        ToolChoiceShape::Gemini => match value.trim().to_ascii_uppercase().as_str() {
            "AUTO" => ToolChoiceMode::Auto,
            "NONE" => ToolChoiceMode::None,
            "ANY" => ToolChoiceMode::Required,
            other => ToolChoiceMode::Other(other.to_owned()),
        },
        ToolChoiceShape::OpenaiChat | ToolChoiceShape::Responses => ToolChoiceMode::from_ir_name(value),
    }
}

fn req_decode_str(protocol: ProtocolId, raw: &RawValue, field: &str) -> Result<String, ProtocolIrError> {
    parse_string(protocol, Direction::Decode, NodeKind::Request, field, raw)
}
fn req_decode_u32(protocol: ProtocolId, raw: &RawValue, field: &str) -> Result<u32, ProtocolIrError> {
    parse_scalar(protocol, Direction::Decode, NodeKind::Request, field, raw, "u32")
}
fn req_invalid(protocol: ProtocolId, direction: Direction, field: &str, message: impl Into<String>) -> ProtocolIrError {
    invalid_field(protocol, direction, NodeKind::Request, field, message)
}
fn req_drop(diagnostics: &mut Vec<ConversionDiagnostic>, protocol: ProtocolId, field: &str, reason: impl Into<String>) {
    diagnostics.push(ConversionDiagnostic::new(
        protocol,
        Direction::Encode,
        NodeKind::Request,
        field,
        DiagnosticKind::DroppedOnEncode,
        reason.into(),
    ));
}
fn config_path(key: &str) -> [String; 2] {
    ["generationConfig".to_owned(), key.to_owned()]
}
fn decode_tool_choice_wire(
    protocol: ProtocolId,
    shape: ToolChoiceShape,
    raw: Box<RawValue>,
    _: &mut Vec<ConversionDiagnostic>,
    stats: &mut EngineStats,
) -> Result<ToolChoice, ProtocolIrError> {
    let trimmed = raw.get().trim();
    if !trimmed.starts_with('{') {
        return Ok(ToolChoice {
            mode: tool_choice_mode_from_wire(shape, &req_decode_str(protocol, &raw, "tool_choice")?),
            ..ToolChoice::default()
        });
    }
    stats.nested_objects_decoded += 1;
    let mut wire = WireObject::parse(raw.get().as_bytes())?;
    let mut choice = ToolChoice::default();
    match shape {
        ToolChoiceShape::OpenaiChat | ToolChoiceShape::Responses => {
            let chat = shape == ToolChoiceShape::OpenaiChat;
            let kind = wire.take("type").map(|r| req_decode_str(protocol, &r, "type")).transpose()?;
            match kind.as_deref() {
                Some("function" | "tool" | "custom") => {
                    choice.mode = ToolChoiceMode::Named;
                    let name_raw = if chat {
                        take_path(&mut wire, &["function".to_owned(), "name".to_owned()], stats)?.or_else(|| wire.take("name"))
                    } else {
                        choice.namespace = wire.take("namespace").map(|r| req_decode_str(protocol, &r, "namespace")).transpose()?;
                        wire.take("name")
                    };
                    let Some(name_raw) = name_raw else {
                        return Err(req_invalid(
                            protocol,
                            Direction::Decode,
                            "name",
                            format!("named {} tool_choice requires a tool name", if chat { "chat" } else { "responses" }),
                        ));
                    };
                    choice.name = Some(req_decode_str(protocol, &name_raw, "name")?);
                }
                Some(value) => choice.mode = tool_choice_mode_from_wire(shape, value),
                None => {
                    if let Some(r) = wire.take("mode") {
                        choice.mode = tool_choice_mode_from_wire(shape, &req_decode_str(protocol, &r, "mode")?);
                    }
                }
            }
        }
        ToolChoiceShape::Anthropic => {
            let Some(kind_raw) = wire.take("type") else {
                return Err(req_invalid(protocol, Direction::Decode, "type", "anthropic tool_choice requires type"));
            };
            choice.mode = tool_choice_mode_from_wire(shape, &req_decode_str(protocol, &kind_raw, "type")?);
            if choice.mode == ToolChoiceMode::Named {
                let Some(name_raw) = wire.take("name") else {
                    return Err(req_invalid(
                        protocol,
                        Direction::Decode,
                        "name",
                        "anthropic tool tool_choice requires a name",
                    ));
                };
                choice.name = Some(req_decode_str(protocol, &name_raw, "name")?);
            }
        }
        ToolChoiceShape::Gemini => {
            let Some(fcc_raw) = wire.take("functionCallingConfig") else {
                if !wire.is_empty() {
                    choice.extensions.insert_raw("toolConfig", raw_from_serialize(&wire)?);
                }
                return Ok(choice);
            };
            stats.nested_objects_decoded += 1;
            let mut fcc = WireObject::parse(fcc_raw.get().as_bytes())?;
            if let Some(r) = fcc.take("mode") {
                choice.mode = tool_choice_mode_from_wire(shape, &req_decode_str(protocol, &r, "mode")?);
            }
            if let Some(names_raw) = fcc.take("allowedFunctionNames") {
                match serde_json::from_str::<Vec<String>>(names_raw.get()) {
                    Ok(names) if names.len() == 1 && choice.mode == ToolChoiceMode::Required => {
                        choice.mode = ToolChoiceMode::Named;
                        choice.name = names.into_iter().next();
                    }
                    _ => fcc.insert_raw("allowedFunctionNames", names_raw),
                }
            }
            if !fcc.is_empty() {
                wire.insert_raw("functionCallingConfig", raw_from_serialize(&fcc)?);
            }
            if !wire.is_empty() {
                choice.extensions.insert_raw("toolConfig", raw_from_serialize(&wire)?);
            }
            return Ok(choice);
        }
    }
    for (key, raw) in wire.into_extensions().into_entries() {
        choice.extensions.insert_raw(key, raw);
    }
    Ok(choice)
}
fn encode_tool_choice_mode(shape: ToolChoiceShape, mode: &ToolChoiceMode) -> String {
    match (shape, mode) {
        (ToolChoiceShape::Anthropic, ToolChoiceMode::Auto) => "auto".to_owned(),
        (ToolChoiceShape::Anthropic, ToolChoiceMode::None) => "none".to_owned(),
        (ToolChoiceShape::Anthropic, ToolChoiceMode::Required) => "any".to_owned(),
        (ToolChoiceShape::Anthropic, ToolChoiceMode::Named) => "tool".to_owned(),
        (ToolChoiceShape::Gemini, ToolChoiceMode::Auto) => "AUTO".to_owned(),
        (ToolChoiceShape::Gemini, ToolChoiceMode::None) => "NONE".to_owned(),
        (ToolChoiceShape::Gemini, ToolChoiceMode::Required | ToolChoiceMode::Named) => "ANY".to_owned(),
        (ToolChoiceShape::Gemini, ToolChoiceMode::Other(v)) => v.to_ascii_uppercase(),
        (_, ToolChoiceMode::Auto) => "auto".to_owned(),
        (_, ToolChoiceMode::None) => "none".to_owned(),
        (_, ToolChoiceMode::Required | ToolChoiceMode::Named) => "required".to_owned(),
        (_, ToolChoiceMode::Other(v)) => v.clone(),
    }
}
fn encode_tool_choice_wire(
    protocol: ProtocolId,
    shape: ToolChoiceShape,
    choice: ToolChoice,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    stats: &mut EngineStats,
) -> Result<Box<RawValue>, ProtocolIrError> {
    let named = choice.mode == ToolChoiceMode::Named;
    if named && choice.name.as_deref().is_none_or(str::is_empty) {
        return Err(req_invalid(protocol, Direction::Encode, "name", "named tool_choice requires a tool name"));
    }
    if named && choice.namespace.as_deref().is_some_and(|v| !v.is_empty()) && shape != ToolChoiceShape::Responses {
        req_drop(
            diagnostics,
            protocol,
            "namespace",
            "tool_choice namespace is only representable by the Responses protocol",
        );
    }
    match shape {
        ToolChoiceShape::OpenaiChat | ToolChoiceShape::Responses => {
            if !named {
                if !choice.extensions.is_empty() {
                    req_drop(
                        diagnostics,
                        protocol,
                        "tool_choice",
                        "scalar tool_choice mode cannot carry tool_choice extensions",
                    );
                }
                return raw_string(&encode_tool_choice_mode(shape, &choice.mode));
            }
            stats.nested_objects_encoded += 1;
            let mut wire = WireObject::from_entries(choice.extensions.into_entries());
            let name = raw_string(choice.name.as_deref().unwrap_or(""))?;
            if shape == ToolChoiceShape::OpenaiChat {
                let mut function = WireObject::default();
                function.insert_raw("name", name);
                wire.insert_raw("function", raw_from_serialize(&function)?);
                stats.nested_objects_encoded += 1;
            } else {
                wire.insert_raw("name", name);
                if let Some(ns) = choice.namespace.as_deref() {
                    wire.insert_raw("namespace", raw_string(ns)?);
                }
            }
            wire.insert_raw("type", raw_string("function")?);
            raw_from_serialize(&wire)
        }
        ToolChoiceShape::Anthropic => {
            stats.nested_objects_encoded += 1;
            let mut wire = WireObject::from_entries(choice.extensions.into_entries());
            wire.insert_raw("type", raw_string(&encode_tool_choice_mode(shape, &choice.mode))?);
            if named {
                wire.insert_raw("name", raw_string(choice.name.as_deref().unwrap_or(""))?);
            }
            raw_from_serialize(&wire)
        }
        ToolChoiceShape::Gemini => {
            stats.nested_objects_encoded += 2;
            let mut tool_config = WireObject::default();
            let mut dropped = Vec::new();
            for (key, raw) in choice.extensions.into_entries() {
                if key == "toolConfig" {
                    tool_config = WireObject::parse(raw.get().as_bytes())?;
                } else {
                    dropped.push(key);
                }
            }
            if !dropped.is_empty() {
                req_drop(
                    diagnostics,
                    protocol,
                    "tool_choice",
                    format!("Gemini toolConfig cannot carry tool_choice extensions: {}", dropped.join(", ")),
                );
            }
            let mut fcc = match tool_config.take("functionCallingConfig") {
                Some(raw) if raw.get().trim_start().starts_with('{') => WireObject::parse(raw.get().as_bytes())?,
                _ => WireObject::default(),
            };
            fcc.insert_raw("mode", raw_string(&encode_tool_choice_mode(shape, &choice.mode))?);
            if named {
                fcc.insert_raw(
                    "allowedFunctionNames",
                    raw_from_serialize(&vec![choice.name.as_deref().unwrap_or("").to_owned()])?,
                );
            }
            tool_config.insert_raw("functionCallingConfig", raw_from_serialize(&fcc)?);
            raw_from_serialize(&tool_config)
        }
    }
}
fn decode_chat_reasoning_wire(protocol: ProtocolId, raw: Box<RawValue>) -> Result<ReasoningConfig, ProtocolIrError> {
    Ok(ReasoningConfig {
        effort: Some(req_decode_str(protocol, &raw, "reasoning_effort")?),
        ..ReasoningConfig::default()
    })
}
fn decode_reasoning_object(
    protocol: ProtocolId,
    raw: &RawValue,
    effort_key: Option<&str>,
    budget_key: Option<&str>,
    summary_key: Option<&str>,
    lowercase_effort: bool,
    stats: &mut EngineStats,
) -> Result<ReasoningConfig, ProtocolIrError> {
    stats.nested_objects_decoded += 1;
    let mut object = WireObject::parse(raw.get().as_bytes())?;
    let mut config = ReasoningConfig::default();
    if let Some(r) = effort_key.and_then(|k| object.take(k)) {
        stats.wire_fields_consumed += 1;
        let effort = req_decode_str(protocol, &r, "effort")?;
        config.effort = Some(if lowercase_effort { effort.to_ascii_lowercase() } else { effort });
    }
    if let Some(r) = budget_key.and_then(|k| object.take(k)) {
        stats.wire_fields_consumed += 1;
        config.max_tokens = Some(req_decode_u32(protocol, &r, "max_tokens")?);
    }
    if let Some(r) = summary_key.and_then(|k| object.take(k)) {
        stats.wire_fields_consumed += 1;
        config.summary = Some(req_decode_str(protocol, &r, "summary")?);
    }
    merge_remaining_extensions(&mut config.extensions, object, stats);
    Ok(config)
}
fn decode_responses_reasoning_wire(protocol: ProtocolId, raw: &RawValue, stats: &mut EngineStats) -> Result<ReasoningConfig, ProtocolIrError> {
    decode_reasoning_object(protocol, raw, Some("effort"), None, Some("summary"), false, stats)
}
fn decode_anthropic_reasoning_wire(
    protocol: ProtocolId,
    thinking: Option<Box<RawValue>>,
    effort: Option<Box<RawValue>>,
    stats: &mut EngineStats,
) -> Result<ReasoningConfig, ProtocolIrError> {
    let mut config = match thinking {
        Some(raw) => decode_reasoning_object(protocol, &raw, None, Some("budget_tokens"), None, false, stats)?,
        None => ReasoningConfig::default(),
    };
    if let Some(r) = effort {
        config.effort = Some(req_decode_str(protocol, &r, "effort")?);
    }
    Ok(config)
}
fn take_gemini_reasoning_wire(extensions: &mut Extensions, stats: &mut EngineStats) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let thinking = extensions.take("thinkingConfig");
    if thinking.is_some() {
        stats.wire_fields_consumed += 1;
    }
    Ok(thinking)
}
fn decode_gemini_reasoning_wire(protocol: ProtocolId, raw: &RawValue, stats: &mut EngineStats) -> Result<ReasoningConfig, ProtocolIrError> {
    decode_reasoning_object(protocol, raw, Some("thinkingLevel"), Some("thinkingBudget"), None, true, stats)
}
fn encode_responses_reasoning(
    protocol: ProtocolId,
    reasoning: ReasoningConfig,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    wire: &mut WireObject,
    stats: &mut EngineStats,
) -> Result<bool, ProtocolIrError> {
    if reasoning.max_tokens.is_some() {
        req_drop(diagnostics, protocol, "reasoning", "Responses reasoning does not support max_tokens");
    }
    let mut object = WireObject::default();
    if let Some(e) = reasoning.effort {
        object.insert_raw("effort", raw_string(&e)?);
    }
    if let Some(s) = reasoning.summary {
        object.insert_raw("summary", raw_string(&s)?);
    }
    for (k, r) in reasoning.extensions.into_entries() {
        object.insert_raw(k, r);
    }
    if object.is_empty() {
        return Ok(false);
    }
    stats.nested_objects_encoded += 1;
    wire.insert_raw("reasoning", raw_from_serialize(&object)?);
    Ok(true)
}
fn encode_chat_reasoning(
    protocol: ProtocolId,
    reasoning: ReasoningConfig,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    wire: &mut WireObject,
) -> Result<bool, ProtocolIrError> {
    if reasoning.max_tokens.is_some() || reasoning.summary.is_some() || !reasoning.extensions.is_empty() {
        req_drop(diagnostics, protocol, "reasoning", "OpenAI Chat reasoning only supports reasoning_effort");
    }
    let Some(e) = reasoning.effort else {
        return Ok(false);
    };
    wire.insert_raw("reasoning_effort", raw_string(&e)?);
    Ok(true)
}
fn encode_anthropic_reasoning(
    protocol: ProtocolId,
    reasoning: ReasoningConfig,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    wire: &mut WireObject,
    stats: &mut EngineStats,
) -> Result<bool, ProtocolIrError> {
    if reasoning.summary.is_some() {
        req_drop(
            diagnostics,
            protocol,
            "reasoning",
            "Anthropic thinking configuration does not support summary",
        );
    }
    let ReasoningConfig {
        effort,
        max_tokens,
        summary: _,
        extensions,
    } = reasoning;
    let mut wrote = false;
    let mut thinking = WireObject::from_entries(extensions.into_entries());
    if let Some(b) = max_tokens {
        thinking.insert_raw("budget_tokens", raw_from_serialize(&b)?);
        if thinking.get("type").is_none() {
            thinking.insert_raw("type", raw_string("enabled")?);
        }
    }
    if !thinking.is_empty() {
        stats.nested_objects_encoded += 1;
        wire.insert_raw("thinking", raw_from_serialize(&thinking)?);
        wrote = true;
    }
    if let Some(e) = effort {
        if let Some(mapped) = map_anthropic_reasoning_effort(&e) {
            insert_path_raw(wire, &["output_config".to_owned(), "effort".to_owned()], raw_string(mapped)?)?;
            wrote = true;
        } else {
            req_drop(diagnostics, protocol, "reasoning", "Anthropic cannot represent reasoning effort value");
        }
    }
    Ok(wrote)
}
fn map_anthropic_reasoning_effort(effort: &str) -> Option<&'static str> {
    match effort.trim().to_ascii_lowercase().as_str() {
        "none" | "minimal" | "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}
fn encode_gemini_reasoning(
    protocol: ProtocolId,
    reasoning: ReasoningConfig,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    wire: &mut WireObject,
    stats: &mut EngineStats,
) -> Result<bool, ProtocolIrError> {
    if reasoning.summary.is_some() {
        req_drop(diagnostics, protocol, "reasoning", "Gemini thinkingConfig does not support summary");
    }
    let ReasoningConfig {
        effort,
        max_tokens,
        summary: _,
        extensions,
    } = reasoning;
    let mut thinking = WireObject::from_entries(extensions.into_entries());
    if let Some(e) = effort {
        thinking.insert_raw("thinkingLevel", raw_string(&e.to_ascii_uppercase())?);
    }
    if let Some(b) = max_tokens {
        thinking.insert_raw("thinkingBudget", raw_from_serialize(&b)?);
    }
    if thinking.is_empty() {
        return Ok(false);
    }
    stats.nested_objects_encoded += 1;
    insert_path_raw(wire, &config_path("thinkingConfig"), raw_from_serialize(&thinking)?)?;
    Ok(true)
}
fn decode_response_format_wire(
    protocol: ProtocolId,
    shape: ResponseFormatShape,
    raw: Box<RawValue>,
    stats: &mut EngineStats,
) -> Result<ResponseFormat, ProtocolIrError> {
    match shape {
        ResponseFormatShape::Gemini => decode_gemini_response_format(protocol, raw, stats),
        ResponseFormatShape::OpenaiChat | ResponseFormatShape::Responses => decode_openai_response_format(protocol, shape, raw, stats),
    }
}
fn take_optional_typed_field<T: DeserializeOwned>(wire: &mut WireObject, key: &str) -> Option<T> {
    let value = wire.get(key).and_then(|raw| serde_json::from_str::<T>(raw.get()).ok())?;
    wire.take(key)?;
    Some(value)
}
fn decode_openai_response_format(
    _: ProtocolId,
    shape: ResponseFormatShape,
    raw: Box<RawValue>,
    stats: &mut EngineStats,
) -> Result<ResponseFormat, ProtocolIrError> {
    let trimmed = raw.get().trim();
    if !trimmed.starts_with('{') {
        return Ok(ResponseFormat::Other(raw));
    }
    stats.nested_objects_decoded += 1;
    let mut wire = WireObject::parse(trimmed.as_bytes())?;
    let kind = wire.take("type").and_then(|r| serde_json::from_str::<String>(r.get()).ok());
    let Some(kind) = kind else {
        return Ok(ResponseFormat::Other(raw));
    };
    match kind.as_str() {
        "text" => Ok(ResponseFormat::Text {
            extensions: wire.into_extensions(),
        }),
        "json_object" => Ok(ResponseFormat::JsonObject {
            extensions: wire.into_extensions(),
        }),
        "json_schema" if shape == ResponseFormatShape::OpenaiChat => {
            let Some(nested_raw) = wire.take("json_schema") else {
                return Ok(ResponseFormat::Other(raw));
            };
            if !nested_raw.get().trim().starts_with('{') {
                return Ok(ResponseFormat::Other(raw));
            }
            stats.nested_objects_decoded += 1;
            let mut nested = WireObject::parse(nested_raw.get().as_bytes())?;
            let name = take_optional_typed_field::<String>(&mut nested, "name");
            let description = take_optional_typed_field::<String>(&mut nested, "description");
            let strict = take_optional_typed_field::<bool>(&mut nested, "strict");
            let Some(schema) = nested.take("schema") else {
                return Ok(ResponseFormat::Other(raw));
            };
            Ok(ResponseFormat::JsonSchema {
                name,
                description,
                schema,
                strict,
                extensions: wire.into_extensions(),
                schema_extensions: nested.into_extensions(),
            })
        }
        "json_schema" => {
            let name = take_optional_typed_field::<String>(&mut wire, "name");
            let description = take_optional_typed_field::<String>(&mut wire, "description");
            let strict = take_optional_typed_field::<bool>(&mut wire, "strict");
            let Some(schema) = wire.take("schema") else {
                return Ok(ResponseFormat::Other(raw));
            };
            Ok(ResponseFormat::JsonSchema {
                name,
                description,
                schema,
                strict,
                extensions: wire.into_extensions(),
                schema_extensions: Extensions::new(),
            })
        }
        _ => Ok(ResponseFormat::Other(raw)),
    }
}
fn decode_gemini_response_format(_: ProtocolId, raw: Box<RawValue>, stats: &mut EngineStats) -> Result<ResponseFormat, ProtocolIrError> {
    let trimmed = raw.get().trim();
    if !trimmed.starts_with('{') {
        return Ok(ResponseFormat::Other(raw));
    }
    stats.nested_objects_decoded += 1;
    let mut wire = WireObject::parse(trimmed.as_bytes())?;
    let mime = take_optional_typed_field::<String>(&mut wire, "responseMimeType");
    let schema = wire.take("responseSchema");
    match (mime.as_deref(), schema) {
        (Some("text/plain"), None) => Ok(ResponseFormat::Text {
            extensions: Extensions::new(),
        }),
        (Some("application/json"), None) => Ok(ResponseFormat::JsonObject {
            extensions: Extensions::new(),
        }),
        (Some("application/json"), Some(schema)) => Ok(ResponseFormat::JsonSchema {
            name: gemini_schema_title(&schema),
            description: None,
            schema,
            strict: None,
            extensions: Extensions::new(),
            schema_extensions: Extensions::new(),
        }),
        (_, Some(schema)) => {
            let mut wire = WireObject::default();
            if let Some(mime) = mime {
                wire.insert_raw("responseMimeType", raw_string(&mime)?);
            }
            wire.insert_raw("responseSchema", schema);
            Ok(ResponseFormat::Other(raw_from_serialize(&wire)?))
        }
        (_, None) => Ok(ResponseFormat::Other(raw)),
    }
}
fn gemini_schema_title(schema: &RawValue) -> Option<String> {
    let trimmed = schema.get().trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let object = WireObject::parse(trimmed.as_bytes()).ok()?;
    serde_json::from_str::<String>(object.get("title")?.get()).ok()
}
fn take_gemini_response_format_wire(extensions: &mut Extensions, stats: &mut EngineStats) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let mime = extensions.take("responseMimeType");
    let schema = extensions.take("responseSchema");
    if mime.is_none() && schema.is_none() {
        return Ok(None);
    }
    let mut wire = WireObject::default();
    for (key, value) in [("responseMimeType", mime), ("responseSchema", schema)] {
        if let Some(value) = value {
            stats.wire_fields_consumed += 1;
            wire.insert_raw(key, value);
        }
    }
    Ok(Some(raw_from_serialize(&wire)?))
}
fn encode_openai_response_format(
    protocol: ProtocolId,
    shape: ResponseFormatShape,
    format: ResponseFormat,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let schema_fields = |mut object: WireObject,
                         name: Option<String>,
                         description: Option<String>,
                         schema: Box<RawValue>,
                         strict: Option<bool>|
     -> Result<WireObject, ProtocolIrError> {
        if let Some(n) = name {
            object.insert_raw("name", raw_string(&n)?);
        }
        if let Some(d) = description {
            object.insert_raw("description", raw_string(&d)?);
        }
        object.insert_raw("schema", schema);
        if let Some(s) = strict {
            object.insert_raw("strict", raw_from_serialize(&s)?);
        }
        Ok(object)
    };
    match format {
        ResponseFormat::Text { extensions } => {
            let mut wire = WireObject::from_entries(extensions.into_entries());
            wire.insert_raw("type", raw_string("text")?);
            Ok(Some(raw_from_serialize(&wire)?))
        }
        ResponseFormat::JsonObject { extensions } => {
            let mut wire = WireObject::from_entries(extensions.into_entries());
            wire.insert_raw("type", raw_string("json_object")?);
            Ok(Some(raw_from_serialize(&wire)?))
        }
        ResponseFormat::JsonSchema {
            name,
            description,
            schema,
            strict,
            extensions,
            schema_extensions,
        } => {
            let outer = WireObject::from_entries(extensions.into_entries());
            let mut wire = if shape == ResponseFormatShape::OpenaiChat {
                stats.nested_objects_encoded += 1;
                let inner = schema_fields(
                    WireObject::from_entries(schema_extensions.into_entries()),
                    name,
                    description,
                    schema,
                    strict,
                )?;
                let mut outer = outer;
                outer.insert_raw("json_schema", raw_from_serialize(&inner)?);
                outer
            } else {
                let mut flat = outer;
                for (k, r) in schema_extensions.into_entries() {
                    flat.insert_raw(k, r);
                }
                schema_fields(flat, name, description, schema, strict)?
            };
            wire.insert_raw("type", raw_string("json_schema")?);
            Ok(Some(raw_from_serialize(&wire)?))
        }
        ResponseFormat::Other(raw) => {
            let trimmed = raw.get().trim();
            let valid = trimmed.starts_with('{')
                && WireObject::parse(trimmed.as_bytes())
                    .ok()
                    .is_some_and(|o| o.get("type").and_then(|v| serde_json::from_str::<String>(v.get()).ok()).is_some());
            if valid {
                Ok(Some(raw))
            } else {
                req_drop(
                    diagnostics,
                    protocol,
                    "response_format",
                    "response_format opaque payload is not a recognizable format object for this protocol",
                );
                Ok(None)
            }
        }
    }
}
fn encode_gemini_response_format(
    protocol: ProtocolId,
    format: ResponseFormat,
    wire: &mut WireObject,
    diagnostics: &mut Vec<ConversionDiagnostic>,
) -> Result<bool, ProtocolIrError> {
    let mime_path = config_path("responseMimeType");
    match format {
        ResponseFormat::Text { extensions } => {
            if !extensions.is_empty() {
                req_drop(
                    diagnostics,
                    protocol,
                    "response_format",
                    "Gemini cannot represent response_format extensions on scalar text format",
                );
            }
            insert_path_raw(wire, &mime_path, raw_string("text/plain")?)?;
            Ok(true)
        }
        ResponseFormat::JsonObject { extensions } => {
            if !extensions.is_empty() {
                req_drop(
                    diagnostics,
                    protocol,
                    "response_format",
                    "Gemini cannot represent response_format extensions on json_object format",
                );
            }
            insert_path_raw(wire, &mime_path, raw_string("application/json")?)?;
            Ok(true)
        }
        ResponseFormat::JsonSchema {
            name,
            description,
            schema,
            strict,
            extensions,
            schema_extensions,
        } => {
            if name.is_some() || description.is_some() || strict.is_some() || !extensions.is_empty() || !schema_extensions.is_empty() {
                req_drop(
                    diagnostics,
                    protocol,
                    "response_format",
                    "Gemini responseSchema cannot represent response_format name/description/strict/extensions; schema payload is preserved",
                );
            }
            insert_path_raw(wire, &mime_path, raw_string("application/json")?)?;
            insert_path_raw(wire, &config_path("responseSchema"), schema)?;
            Ok(true)
        }
        ResponseFormat::Other(raw) => {
            let trimmed = raw.get().trim();
            if trimmed.starts_with('{') {
                let mut object = WireObject::parse(trimmed.as_bytes())?;
                let mime = object.take("responseMimeType");
                let schema = object.take("responseSchema");
                if mime.is_none() && schema.is_none() {
                    req_drop(
                        diagnostics,
                        protocol,
                        "response_format",
                        "Gemini cannot represent opaque response_format payload",
                    );
                    return Ok(false);
                }
                if !object.is_empty() {
                    req_drop(
                        diagnostics,
                        protocol,
                        "response_format",
                        "Gemini response_format opaque payload has unsupported fields",
                    );
                }
                if let Some(mime) = mime {
                    insert_path_raw(wire, &mime_path, mime)?;
                }
                if let Some(schema) = schema {
                    insert_path_raw(wire, &config_path("responseSchema"), schema)?;
                }
                Ok(true)
            } else if trimmed.starts_with('"') {
                insert_path_raw(wire, &mime_path, raw)?;
                Ok(true)
            } else {
                req_drop(
                    diagnostics,
                    protocol,
                    "response_format",
                    "Gemini cannot represent opaque response_format payload",
                );
                Ok(false)
            }
        }
    }
}
fn encode_response_format_into(
    protocol: ProtocolId,
    shape: ResponseFormatShape,
    format: ResponseFormat,
    wire: &mut WireObject,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    stats: &mut EngineStats,
) -> Result<bool, ProtocolIrError> {
    match shape {
        ResponseFormatShape::OpenaiChat => {
            let Some(raw) = encode_openai_response_format(protocol, shape, format, diagnostics, stats)? else {
                return Ok(false);
            };
            wire.insert_raw("response_format", raw);
            Ok(true)
        }
        ResponseFormatShape::Responses => {
            let Some(raw) = encode_openai_response_format(protocol, shape, format, diagnostics, stats)? else {
                return Ok(false);
            };
            insert_path_raw(wire, &["text".to_owned(), "format".to_owned()], raw)?;
            Ok(true)
        }
        ResponseFormatShape::Gemini => encode_gemini_response_format(protocol, format, wire, diagnostics),
    }
}

fn encode_request_value(protocol: ProtocolId, field: &str, request: &CanonicalRequest) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    match field {
        "model" => optional_raw(request.model.as_ref()),
        "stream" => optional_raw(request.stream),
        _ => Err(typed_field_not_implemented(
            protocol,
            Direction::Encode,
            NodeKind::Request,
            field,
            "typed request field encoder is not implemented for direct/hook rule",
        )),
    }
}

fn encode_response_value(protocol: ProtocolId, field: &str, response: &CanonicalResponse) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    match field {
        "id" => optional_raw(response.id.as_ref()),
        "model" => optional_raw(response.model.as_ref()),
        "status" => Ok(Some(raw_string(response.status.as_ir_name())?)),
        "finish" => optional_raw(response.finish.as_ref().map(FinishReason::as_ir_name)),
        _ => Err(typed_field_not_implemented(
            protocol,
            Direction::Encode,
            NodeKind::Response,
            field,
            "typed response field encoder is not implemented for direct/hook rule",
        )),
    }
}

fn optional_raw<T: serde::Serialize>(value: Option<T>) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    value.map(|item| raw_from_serialize(&item)).transpose()
}

fn typed_field_not_implemented(protocol: ProtocolId, direction: Direction, node: NodeKind, field: &str, message: &'static str) -> ProtocolIrError {
    ProtocolIrError::InvalidFieldValue {
        protocol,
        direction,
        node,
        field: field.to_owned(),
        message: message.to_owned(),
    }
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
    values.get(&wire_value).cloned().ok_or_else(|| ProtocolIrError::InvalidFieldValue {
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
    let presence = [
        ("model", request.model.is_some()),
        ("items", !request.items.is_empty()),
        ("tools", !request.tools.is_empty()),
        ("tool_choice", request.tool_choice.is_some()),
        ("sampling", request.sampling != Sampling::default()),
        ("reasoning", request.reasoning.is_some()),
        ("response_format", request.response_format.is_some()),
        ("stream", request.stream.is_some()),
        ("metadata", !request.metadata.is_empty()),
    ];
    presence.iter().any(|(name, present)| *name == field && *present)
}

fn response_field_present(response: &CanonicalResponse, field: &str) -> bool {
    match field {
        "id" => response.id.is_some(),
        "model" => response.model.is_some(),
        "status" => response.status_present,
        "items" => !response.items.is_empty() || response.items_present,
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
