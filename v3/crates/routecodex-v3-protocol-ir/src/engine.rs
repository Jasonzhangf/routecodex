use crate::diagnostics::{ConversionDiagnostic, DiagnosticKind, ProtocolIrError};
use crate::hooks::HookRegistry;
use crate::model::{
    CanonicalRequest, CanonicalResponse, CanonicalStreamEvent, ContentPart, ContentPartKind,
    FinishReason, Item, Message, Reasoning, ReasoningConfig, ResponseFormat, ResponseStatus, Role,
    Sampling, StreamEvent, ToolCall, ToolChoice, ToolChoiceMode, ToolDeclaration, ToolKind,
    ToolResult, Usage,
};
use crate::registry::ProtocolRegistry;
use crate::schema::schema_for;
use crate::tables::{
    ContentEmbeddedSpec, FieldRule, ItemStreamSource, ItemVariantSpec, NodeRuleSet, Predicate,
    ReasoningShape, ResponseFormatShape, RuleOp, StreamEventVariant, StreamMatch,
    ToolArgumentsWire, ToolChoiceShape,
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
            if let Some(existing) = wire.take(&key) {
                let merged = merge_extension_raw(&existing, raw)?;
                wire.insert_raw(key, merged);
            } else {
                wire.insert_raw(key, raw);
            }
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

    pub fn decode_stream_event(
        &self,
        protocol: ProtocolId,
        bytes: &[u8],
    ) -> Result<DecodeOutcome<CanonicalStreamEvent>, ProtocolIrError> {
        let wire = WireObject::parse(bytes)?;
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::StreamEvent)?;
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
        let variant = rules.stream_variants.iter().find(|variant| {
            self.stream_match_matches(&variant.match_rule, &wire)
                .unwrap_or(false)
        });
        let Some(variant) = variant else {
            let kind = wire
                .get("type")
                .and_then(parse_optional_string)
                .unwrap_or_else(|| "unknown".to_owned());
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
        let event = self.decode_stream_variant(
            protocol,
            variant,
            &mut remaining,
            &mut diagnostics,
            &mut stats,
        )?;
        let mut extensions = Extensions::new();
        merge_remaining_extensions(&mut extensions, remaining, &mut stats);
        Ok(DecodeOutcome {
            value: CanonicalStreamEvent { event, extensions },
            diagnostics,
            stats,
        })
    }

    pub fn encode_stream_event(
        &self,
        protocol: ProtocolId,
        event: CanonicalStreamEvent,
    ) -> Result<EncodeOutcome, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::StreamEvent)?;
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
        let variant = rules
            .stream_variants
            .iter()
            .find(|variant| variant.kind == kind);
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
        self.encode_stream_variant(
            protocol,
            variant,
            &event.event,
            &mut wire,
            &mut diagnostics,
            &mut stats,
        )?;
        for (key, raw) in event.extensions.into_entries() {
            merge_stream_extension_field(&mut wire, key, raw, &mut stats)?;
        }
        Ok(EncodeOutcome {
            wire,
            diagnostics,
            stats,
        })
    }

    fn stream_match_matches(
        &self,
        rule: &StreamMatch,
        wire: &WireObject,
    ) -> Result<bool, ProtocolIrError> {
        match rule {
            StreamMatch::PathEquals { path, value } => {
                let Some(raw) = read_path_raw(wire, &split_stream_path(path)?)? else {
                    return Ok(false);
                };
                Ok(parse_optional_string(&raw).as_deref() == Some(value.as_str()))
            }
            StreamMatch::PathPresent { path } => {
                Ok(read_path_raw(wire, &split_stream_path(path)?)?
                    .is_some_and(|raw| raw.get().trim() != "null"))
            }
            StreamMatch::PathAbsent { path } => Ok(read_path_raw(wire, &split_stream_path(path)?)?
                .is_none_or(|raw| raw.get().trim() == "null")),
            StreamMatch::AllPresent { paths } => {
                for path in paths {
                    let present = read_path_raw(wire, &split_stream_path(path)?)?
                        .is_some_and(|raw| raw.get().trim() != "null");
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
        let field = variant.kind.as_str();
        match variant.kind.as_str() {
            "response_started" => Ok(StreamEvent::ResponseStarted {
                id: take_stream_optional_string(
                    protocol,
                    wire,
                    variant.id.as_deref(),
                    "id",
                    stats,
                )?,
                model: take_stream_optional_string(
                    protocol,
                    wire,
                    variant.model.as_deref(),
                    "model",
                    stats,
                )?,
            }),
            "content_delta" => Ok(StreamEvent::ContentDelta {
                index: take_stream_index(
                    protocol,
                    wire,
                    variant.index.as_deref(),
                    variant.default_index.unwrap_or(0),
                    "index",
                    stats,
                )?,
                part_index: take_stream_index(
                    protocol,
                    wire,
                    variant.part_index.as_deref(),
                    variant.default_part_index.unwrap_or(0),
                    "part_index",
                    stats,
                )?,
                delta: take_stream_optional_string(
                    protocol,
                    wire,
                    variant.delta.as_deref(),
                    "delta",
                    stats,
                )?
                .unwrap_or_default(),
            }),
            "reasoning_delta" => Ok(StreamEvent::ReasoningDelta {
                index: take_stream_index(
                    protocol,
                    wire,
                    variant.index.as_deref(),
                    variant.default_index.unwrap_or(0),
                    "index",
                    stats,
                )?,
                delta: take_stream_optional_string(
                    protocol,
                    wire,
                    variant.delta.as_deref(),
                    "delta",
                    stats,
                )?
                .unwrap_or_default(),
            }),
            "tool_call_delta" => {
                let raw = take_stream_path_opt(wire, variant.arguments_delta.as_deref(), stats)?;
                let arguments_delta = match raw {
                    Some(raw) if raw.get().trim_start().starts_with('"') => parse_string(
                        protocol,
                        Direction::Decode,
                        NodeKind::StreamEvent,
                        "arguments_delta",
                        &raw,
                    )?,
                    Some(raw) => raw.get().trim().to_owned(),
                    None => String::new(),
                };
                Ok(StreamEvent::ToolCallDelta {
                    index: take_stream_index(
                        protocol,
                        wire,
                        variant.index.as_deref(),
                        variant.default_index.unwrap_or(0),
                        "index",
                        stats,
                    )?,
                    call_id: take_stream_optional_string(
                        protocol,
                        wire,
                        variant.call_id.as_deref(),
                        "call_id",
                        stats,
                    )?,
                    name: take_stream_optional_string(
                        protocol,
                        wire,
                        variant.name.as_deref(),
                        "name",
                        stats,
                    )?,
                    arguments_delta,
                })
            }
            "usage" => {
                let raw = take_stream_path_opt(wire, variant.usage.as_deref(), stats)?.ok_or_else(
                    || ProtocolIrError::MissingRequiredField {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::StreamEvent,
                        field: "usage".to_owned(),
                    },
                )?;
                let usage_wire: WireObject = serde_json::from_str(raw.get())?;
                let usage = self.decode_usage_node(protocol, usage_wire, diagnostics, stats)?;
                Ok(StreamEvent::Usage { usage })
            }
            "response_completed" => {
                let mut response = if let Some(path) = variant.response.as_deref() {
                    let raw = take_stream_path_opt(wire, Some(path), stats)?.ok_or_else(|| {
                        ProtocolIrError::MissingRequiredField {
                            protocol,
                            direction: Direction::Decode,
                            node: NodeKind::StreamEvent,
                            field: "response".to_owned(),
                        }
                    })?;
                    let outcome = self.decode_response(protocol, raw.get().as_bytes())?;
                    diagnostics.extend(outcome.diagnostics);
                    merge_engine_stats(stats, &outcome.stats);
                    outcome.value
                } else {
                    CanonicalResponse::default()
                };
                if let Some(id) =
                    take_stream_optional_string(protocol, wire, variant.id.as_deref(), "id", stats)?
                {
                    response.id = Some(id);
                }
                if let Some(model) = take_stream_optional_string(
                    protocol,
                    wire,
                    variant.model.as_deref(),
                    "model",
                    stats,
                )? {
                    response.model = Some(model);
                }
                if let Some(raw) = take_stream_path_opt(wire, variant.finish.as_deref(), stats)? {
                    let finish =
                        decode_stream_finish(protocol, "finish", &raw, &variant.finish_values)?;
                    response.finish = Some(FinishReason::from_ir_name(&finish));
                }
                if let Some(raw) = take_stream_path_opt(wire, variant.usage.as_deref(), stats)? {
                    let usage_wire: WireObject = serde_json::from_str(raw.get())?;
                    response.usage =
                        Some(self.decode_usage_node(protocol, usage_wire, diagnostics, stats)?);
                }
                Ok(StreamEvent::ResponseCompleted { response })
            }
            "error" => {
                let code = take_stream_optional_string(
                    protocol,
                    wire,
                    variant.code.as_deref(),
                    "code",
                    stats,
                )?;
                let error_type = if variant.error_type == variant.code {
                    code.clone()
                } else {
                    take_stream_optional_string(
                        protocol,
                        wire,
                        variant.error_type.as_deref(),
                        "error_type",
                        stats,
                    )?
                };
                Ok(StreamEvent::Error {
                    code,
                    message: take_stream_optional_string(
                        protocol,
                        wire,
                        variant.message.as_deref(),
                        "message",
                        stats,
                    )?
                    .unwrap_or_default(),
                    error_type,
                })
            }
            "item_added" | "item_done" => {
                let index = take_stream_index(
                    protocol,
                    wire,
                    variant.index.as_deref(),
                    variant.default_index.unwrap_or(0),
                    "index",
                    stats,
                )?;
                let kind = if let Some(const_kind) = &variant.item_kind_const {
                    Some(const_kind.clone())
                } else {
                    peek_stream_optional_string(
                        protocol,
                        wire,
                        variant.item_kind.as_deref(),
                        "item_kind",
                    )?
                };
                let raw_item = take_stream_path_opt(wire, variant.item.as_deref(), stats)?;
                let item = match raw_item {
                    Some(raw) => Some(self.decode_stream_item(
                        protocol,
                        variant,
                        raw,
                        kind,
                        diagnostics,
                        stats,
                    )?),
                    None => None,
                };
                let _ = field;
                if variant.kind == "item_added" {
                    let item = item.ok_or_else(|| ProtocolIrError::MissingRequiredField {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::StreamEvent,
                        field: "item".to_owned(),
                    })?;
                    Ok(StreamEvent::ItemAdded { index, item })
                } else {
                    Ok(StreamEvent::ItemDone { index, item })
                }
            }
            other => Err(ProtocolIrError::Unsupported {
                node: NodeKind::StreamEvent,
                field: other.to_owned(),
                reason: format!("stream event kind {other} is not implemented"),
            }),
        }
        .map_err(|error| match error {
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
                field: if inner_field.is_empty() {
                    field.to_owned()
                } else {
                    inner_field
                },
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
                self.decode_message_node(protocol, wire, diagnostics, stats)
                    .map(Item::Message)
            }
            NodeKind::ToolCall => {
                let wire = WireObject::parse(raw.get().as_bytes())?;
                self.decode_tool_call_node(protocol, wire, diagnostics, stats)
                    .map(Item::ToolCall)
            }
            NodeKind::ToolResult => {
                let wire = WireObject::parse(raw.get().as_bytes())?;
                self.decode_tool_result_node(protocol, wire, diagnostics, stats)
                    .map(Item::ToolResult)
            }
            NodeKind::Reasoning => {
                let wire = WireObject::parse(raw.get().as_bytes())?;
                self.decode_reasoning_node(protocol, wire, diagnostics, stats)
                    .map(Item::Reasoning)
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
                    format!(
                        "stream item could not be decoded as {} and is preserved opaquely",
                        node.as_str()
                    ),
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
                let wire =
                    self.encode_message_node(protocol, message.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
            Item::ToolCall(call) => {
                stats.nested_objects_encoded += 1;
                let wire =
                    self.encode_tool_call_node(protocol, call.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
            Item::ToolResult(result) => {
                stats.nested_objects_encoded += 1;
                let wire =
                    self.encode_tool_result_node(protocol, result.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
            Item::Reasoning(reasoning) => {
                stats.nested_objects_encoded += 1;
                let wire =
                    self.encode_reasoning_node(protocol, reasoning.clone(), diagnostics, stats)?;
                Ok(Some(raw_from_serialize(&wire)?))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_stream_variant(
        &self,
        protocol: ProtocolId,
        variant: &StreamEventVariant,
        event: &StreamEvent,
        wire: &mut WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<(), ProtocolIrError> {
        if let Some(event_type) = &variant.emit_type {
            wire.insert_raw("type".to_owned(), raw_string(event_type)?);
            stats.wire_fields_emitted += 1;
        }
        for (path, value) in &variant.const_fields {
            insert_stream_path(wire, path, raw_from_serialize(value)?, stats)?;
        }
        match event {
            StreamEvent::ResponseStarted { id, model } => {
                put_stream_string(wire, variant.id.as_deref(), id.as_deref(), stats)?;
                put_stream_string(wire, variant.model.as_deref(), model.as_deref(), stats)?;
            }
            StreamEvent::ContentDelta {
                index,
                part_index,
                delta,
            } => {
                put_stream_index(
                    wire,
                    variant.index.as_deref(),
                    if variant.index.is_some() {
                        Some(*index)
                    } else {
                        None
                    },
                    stats,
                )?;
                put_stream_index(
                    wire,
                    variant.part_index.as_deref(),
                    if variant.part_index.is_some() {
                        Some(*part_index)
                    } else {
                        None
                    },
                    stats,
                )?;
                put_stream_string(wire, variant.delta.as_deref(), Some(delta.as_str()), stats)?;
            }
            StreamEvent::ReasoningDelta { index, delta } => {
                put_stream_index(
                    wire,
                    variant.index.as_deref(),
                    if variant.index.is_some() {
                        Some(*index)
                    } else {
                        None
                    },
                    stats,
                )?;
                put_stream_string(wire, variant.delta.as_deref(), Some(delta.as_str()), stats)?;
            }
            StreamEvent::ToolCallDelta {
                index,
                call_id,
                name,
                arguments_delta,
            } => {
                put_stream_index(
                    wire,
                    variant.index.as_deref(),
                    if variant.index.is_some() {
                        Some(*index)
                    } else {
                        None
                    },
                    stats,
                )?;
                put_stream_string(wire, variant.call_id.as_deref(), call_id.as_deref(), stats)?;
                put_stream_string(wire, variant.name.as_deref(), name.as_deref(), stats)?;
                if let Some(path) = variant.arguments_delta.as_deref() {
                    let raw = if variant.arguments_delta_json {
                        let trimmed = arguments_delta.trim();
                        if trimmed.starts_with('{') || trimmed.starts_with('[') {
                            match serde_json::from_str::<Box<RawValue>>(trimmed) {
                                Ok(raw) => raw,
                                Err(_) => raw_string(arguments_delta)?,
                            }
                        } else {
                            raw_string(arguments_delta)?
                        }
                    } else {
                        raw_string(arguments_delta)?
                    };
                    insert_stream_path(wire, path, raw, stats)?;
                }
            }
            StreamEvent::Usage { usage } => {
                let path =
                    variant
                        .usage
                        .as_deref()
                        .ok_or_else(|| ProtocolIrError::Unsupported {
                            node: NodeKind::StreamEvent,
                            field: "usage".to_owned(),
                            reason: format!("{protocol} encode variant for usage has no wire path"),
                        })?;
                let usage_wire = self.encode_usage_node(protocol, usage.clone(), stats)?;
                insert_stream_path(wire, path, raw_from_serialize(&usage_wire)?, stats)?;
            }
            StreamEvent::ResponseCompleted { response } => {
                if let Some(path) = variant.response.as_deref() {
                    let outcome = self.encode_response(protocol, response.clone())?;
                    diagnostics.extend(outcome.diagnostics);
                    merge_engine_stats(stats, &outcome.stats);
                    insert_stream_path(wire, path, raw_from_serialize(&outcome.wire)?, stats)?;
                } else {
                    put_stream_string(wire, variant.id.as_deref(), response.id.as_deref(), stats)?;
                    put_stream_string(
                        wire,
                        variant.model.as_deref(),
                        response.model.as_deref(),
                        stats,
                    )?;
                    if let (Some(path), Some(finish)) =
                        (variant.finish.as_deref(), response.finish.as_ref())
                    {
                        let wire_finish = encode_stream_finish(
                            protocol,
                            finish.as_ir_name(),
                            &variant.finish_values,
                        )?;
                        insert_stream_path(wire, path, raw_string(&wire_finish)?, stats)?;
                    }
                    if let (Some(path), Some(usage)) =
                        (variant.usage.as_deref(), response.usage.clone())
                    {
                        let usage_wire = self.encode_usage_node(protocol, usage, stats)?;
                        insert_stream_path(wire, path, raw_from_serialize(&usage_wire)?, stats)?;
                    }
                }
            }
            StreamEvent::Error {
                code,
                message,
                error_type,
            } => {
                put_stream_string(wire, variant.code.as_deref(), code.as_deref(), stats)?;
                put_stream_string(
                    wire,
                    variant.message.as_deref(),
                    Some(message.as_str()),
                    stats,
                )?;
                put_stream_string(
                    wire,
                    variant.error_type.as_deref(),
                    error_type.as_deref(),
                    stats,
                )?;
            }
            StreamEvent::ItemAdded { index, item } => {
                put_stream_index(
                    wire,
                    variant.index.as_deref(),
                    if variant.index.is_some() {
                        Some(*index)
                    } else {
                        None
                    },
                    stats,
                )?;
                if let Some(path) = variant.item.as_deref() {
                    if let Some(raw) =
                        self.encode_stream_item(protocol, item, diagnostics, stats)?
                    {
                        insert_stream_path(wire, path, raw, stats)?;
                    }
                }
            }
            StreamEvent::ItemDone { index, item } => {
                put_stream_index(
                    wire,
                    variant.index.as_deref(),
                    if variant.index.is_some() {
                        Some(*index)
                    } else {
                        None
                    },
                    stats,
                )?;
                if let (Some(path), Some(item)) = (variant.item.as_deref(), item) {
                    if let Some(raw) =
                        self.encode_stream_item(protocol, item, diagnostics, stats)?
                    {
                        insert_stream_path(wire, path, raw, stats)?;
                    }
                }
            }
            StreamEvent::Extension { kind, payload } => {
                let target = variant.emit_type.as_deref().unwrap_or(kind.as_str());
                wire.insert_raw("type".to_owned(), raw_string(target)?);
                wire.insert_raw("payload".to_owned(), payload.clone());
            }
        }
        collect_unmapped_stream_diagnostics(protocol, variant, event, diagnostics);
        Ok(())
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
                preserve_wire: _,
                preserve_unknown: _,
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
            RuleOp::List {
                wire: wire_key,
                node: nested_node,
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
                    match (rule.field.as_str(), *nested_node) {
                        ("tools", NodeKind::ToolDeclaration) => {
                            value.tools =
                                self.decode_tool_list(protocol, &raw, diagnostics, stats)?;
                        }
                        (field, node) => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction,
                                node: NodeKind::Request,
                                field: field.to_owned(),
                                message: format!(
                                    "request list decoder for node {} is not implemented",
                                    node.as_str()
                                ),
                            });
                        }
                    }
                }
            }
            RuleOp::NestedList {
                wire: wire_key,
                inner_wire,
                node: nested_node,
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
                    if rule.field != "tools" || *nested_node != NodeKind::ToolDeclaration {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction,
                            node: NodeKind::Request,
                            field: rule.field.clone(),
                            message: "nested list decoder only supports tools".to_owned(),
                        });
                    }
                    value.tools = self.decode_nested_tool_list(
                        protocol,
                        &raw,
                        inner_wire,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::ItemList {
                wire: wire_key,
                discriminant,
                variants,
                default_node,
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
                    if rule.field != "items" {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction,
                            node: NodeKind::Request,
                            field: rule.field.clone(),
                            message: "item list decoder is only supported for request items"
                                .to_owned(),
                        });
                    }
                    value.items = self.decode_item_list(
                        protocol,
                        &raw,
                        discriminant,
                        variants,
                        *default_node,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::Flatten {
                wire: wire_keys,
                node: nested_node,
            } => {
                self.decode_spread_sampling(
                    protocol,
                    rule,
                    wire,
                    value,
                    diagnostics,
                    stats,
                    wire_keys,
                    *nested_node,
                )?;
            }
            RuleOp::StringMap { wire: wire_key } => {
                if let Some(raw) = take_required(
                    wire,
                    wire_key,
                    rule,
                    protocol,
                    direction,
                    NodeKind::Request,
                    stats,
                )? {
                    value.metadata = self.decode_string_map(&raw)?;
                }
            }
            RuleOp::ItemStream {
                wire: wire_key,
                item_field,
                index_field: _,
                discriminant,
                variants,
                default_node,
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
                    if rule.field != "items" {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction,
                            node: NodeKind::Request,
                            field: rule.field.clone(),
                            message: "item stream decoder is only supported for request items"
                                .to_owned(),
                        });
                    }
                    value.items = self.decode_item_stream(
                        protocol,
                        &raw,
                        item_field.as_deref(),
                        discriminant,
                        variants,
                        *default_node,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::ItemStreams { sources } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: "item streams decoder is only supported for request items"
                            .to_owned(),
                    });
                }
                let mut combined = Vec::new();
                for source in sources {
                    if let Some(raw) = wire.take(&source.wire) {
                        stats.wire_fields_consumed += 1;
                        let decoded = self.decode_item_stream_source(
                            protocol,
                            source,
                            &raw,
                            diagnostics,
                            stats,
                        )?;
                        combined.extend(decoded);
                    }
                }
                if combined.is_empty() && rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Request,
                        rule,
                    ));
                }
                value.items.extend(combined);
            }
            RuleOp::Path { path } => {
                if let Some(raw) = take_path(wire, path, stats)? {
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
            RuleOp::PeekPath { path } => {
                if let Some(raw) = read_path_raw(wire, path)? {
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
            RuleOp::Rest
            | RuleOp::Content { .. }
            | RuleOp::ContentPath { .. }
            | RuleOp::ContentUrl { .. }
            | RuleOp::ConstWhen { .. }
            | RuleOp::TextList { .. }
            | RuleOp::ToolArguments { .. } => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction,
                    node: NodeKind::Request,
                    field: rule.field.clone(),
                    message: "table op is not valid on request fields".to_owned(),
                });
            }
            RuleOp::ToolChoice {
                wire: wire_key,
                shape,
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
                    value.tool_choice = Some(decode_tool_choice_wire(
                        protocol,
                        *shape,
                        raw,
                        diagnostics,
                        stats,
                    )?);
                }
            }
            RuleOp::ResponseFormat { shape } => {
                let raw = match shape {
                    ResponseFormatShape::OpenaiChat => take_required(
                        wire,
                        "response_format",
                        rule,
                        protocol,
                        direction,
                        NodeKind::Request,
                        stats,
                    )?,
                    ResponseFormatShape::Responses => {
                        take_path(wire, &["text".to_owned(), "format".to_owned()], stats)?
                    }
                    ResponseFormatShape::Gemini => {
                        take_gemini_response_format_wire(&mut value.sampling.extensions, stats)?
                    }
                };
                if let Some(raw) = raw {
                    value.response_format =
                        Some(decode_response_format_wire(protocol, *shape, raw, stats)?);
                }
            }
            RuleOp::Reasoning { shape } => {
                let decoded = match shape {
                    ReasoningShape::OpenaiChat => take_required(
                        wire,
                        "reasoning_effort",
                        rule,
                        protocol,
                        direction,
                        NodeKind::Request,
                        stats,
                    )?
                    .map(|raw| decode_chat_reasoning_wire(protocol, raw))
                    .transpose()?,
                    ReasoningShape::Responses => take_required(
                        wire,
                        "reasoning",
                        rule,
                        protocol,
                        direction,
                        NodeKind::Request,
                        stats,
                    )?
                    .map(|raw| decode_responses_reasoning_wire(protocol, &raw, stats))
                    .transpose()?,
                    ReasoningShape::Anthropic => {
                        let thinking = wire.take("thinking");
                        if thinking.is_some() {
                            stats.wire_fields_consumed += 1;
                        }
                        let effort = take_path(
                            wire,
                            &["output_config".to_owned(), "effort".to_owned()],
                            stats,
                        )?;
                        if thinking.is_none() && effort.is_none() {
                            None
                        } else {
                            Some(decode_anthropic_reasoning_wire(
                                protocol, thinking, effort, stats,
                            )?)
                        }
                    }
                    ReasoningShape::Gemini => {
                        take_gemini_reasoning_wire(&mut value.sampling.extensions, stats)?
                            .map(|raw| decode_gemini_reasoning_wire(protocol, &raw, stats))
                            .transpose()?
                    }
                };
                if let Some(reasoning) = decoded {
                    value.reasoning = Some(reasoning);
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
            RuleOp::PresenceEnum { .. } | RuleOp::EnumPath { .. } => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction,
                    node: NodeKind::Request,
                    field: rule.field.clone(),
                    message: "table op is not valid on request fields".to_owned(),
                });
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
                preserve_wire: _,
                preserve_unknown: _,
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
            RuleOp::ItemList {
                wire: wire_key,
                discriminant,
                variants,
                default_node,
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
                    if rule.field != "items" {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction,
                            node: NodeKind::Response,
                            field: rule.field.clone(),
                            message: "item list decoder is only supported for response items"
                                .to_owned(),
                        });
                    }
                    value.items = self.decode_item_list(
                        protocol,
                        &raw,
                        discriminant,
                        variants,
                        *default_node,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::ItemStream {
                wire: wire_key,
                item_field,
                index_field: _,
                discriminant,
                variants,
                default_node,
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
                    if rule.field != "items" {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction,
                            node: NodeKind::Response,
                            field: rule.field.clone(),
                            message: "item stream decoder is only supported for response items"
                                .to_owned(),
                        });
                    }
                    value.items = self.decode_item_stream(
                        protocol,
                        &raw,
                        item_field.as_deref(),
                        discriminant,
                        variants,
                        *default_node,
                        diagnostics,
                        stats,
                    )?;
                }
            }
            RuleOp::ItemStreams { sources } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Response,
                        field: rule.field.clone(),
                        message: "item streams decoder is only supported for response items"
                            .to_owned(),
                    });
                }
                let mut combined = Vec::new();
                for source in sources {
                    if let Some(raw) = wire.take(&source.wire) {
                        stats.wire_fields_consumed += 1;
                        let decoded = self.decode_item_stream_source(
                            protocol,
                            source,
                            &raw,
                            diagnostics,
                            stats,
                        )?;
                        combined.extend(decoded);
                    }
                }
                if combined.is_empty() && rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Response,
                        rule,
                    ));
                }
                value.items.extend(combined);
            }
            RuleOp::Path { path } => {
                if let Some(raw) = take_path(wire, path, stats)? {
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
            RuleOp::PeekPath { path } => {
                if let Some(raw) = read_path_raw(wire, path)? {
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
            RuleOp::EnumPath { path, values } => {
                if let Some(raw) = read_path_raw(wire, path)? {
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
            RuleOp::List { .. }
            | RuleOp::NestedList { .. }
            | RuleOp::PresenceEnum { .. }
            | RuleOp::Content { .. }
            | RuleOp::TextList { .. }
            | RuleOp::Flatten { .. }
            | RuleOp::StringMap { .. }
            | RuleOp::Rest
            | RuleOp::ContentPath { .. }
            | RuleOp::ContentUrl { .. }
            | RuleOp::ConstWhen { .. }
            | RuleOp::ToolArguments { .. }
            | RuleOp::ToolChoice { .. }
            | RuleOp::ResponseFormat { .. }
            | RuleOp::Reasoning { .. } => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction,
                    node: NodeKind::Response,
                    field: rule.field.clone(),
                    message: "table op is not valid on response fields".to_owned(),
                });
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
                _ => {}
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
                _ => {}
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
                _ => {}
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
                preserve_wire: _,
                preserve_unknown: _,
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
            RuleOp::List {
                wire: wire_key,
                node: nested_node,
            } => {
                if *nested_node != NodeKind::ToolDeclaration || rule.field != "tools" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: format!(
                            "request list encoder for node {} is not implemented",
                            nested_node.as_str()
                        ),
                    });
                }
                if !request.tools.is_empty() {
                    let tools = std::mem::take(&mut request.tools);
                    let raw = self.encode_tool_list(protocol, tools, diagnostics, stats)?;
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
            RuleOp::NestedList {
                wire: wire_key,
                inner_wire,
                node: nested_node,
            } => {
                if rule.field != "tools" || *nested_node != NodeKind::ToolDeclaration {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: "nested list encoder only supports tools".to_owned(),
                    });
                }
                if !request.tools.is_empty() {
                    let tools = std::mem::take(&mut request.tools);
                    let raw = self.encode_nested_tool_list(
                        protocol,
                        tools,
                        inner_wire,
                        diagnostics,
                        stats,
                    )?;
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
            RuleOp::ItemList {
                wire: wire_key,
                discriminant,
                variants,
                default_node: _,
            } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: "item list encoder is only supported for request items".to_owned(),
                    });
                }
                if !request.items.is_empty() {
                    let items = std::mem::take(&mut request.items);
                    let raw = self.encode_item_list(
                        protocol,
                        items,
                        discriminant,
                        variants,
                        diagnostics,
                        stats,
                    )?;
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
            RuleOp::Flatten {
                wire: wire_keys,
                node: nested_node,
            } => {
                if *nested_node != NodeKind::Sampling {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: format!(
                            "request flatten encoder for node {} is not implemented",
                            nested_node.as_str()
                        ),
                    });
                }
                let sampling = std::mem::take(&mut request.sampling);
                self.encode_spread_sampling(
                    protocol,
                    sampling,
                    wire,
                    diagnostics,
                    stats,
                    wire_keys,
                )?;
            }
            RuleOp::StringMap { wire: wire_key } => {
                if !request.metadata.is_empty() {
                    let metadata = std::mem::take(&mut request.metadata);
                    let raw = self.encode_string_map(metadata)?;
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
            RuleOp::ItemStream {
                wire: wire_key,
                item_field,
                index_field,
                discriminant,
                variants,
                default_node: _,
            } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: "item stream encoder is only supported for request items"
                            .to_owned(),
                    });
                }
                if !request.items.is_empty() {
                    let items = std::mem::take(&mut request.items);
                    let raw = self.encode_item_stream(
                        protocol,
                        items,
                        item_field.as_deref(),
                        index_field.as_deref(),
                        discriminant,
                        variants,
                        diagnostics,
                        stats,
                    )?;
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
            RuleOp::ItemStreams { sources } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: "item streams encoder is only supported for request items"
                            .to_owned(),
                    });
                }
                let mut items = std::mem::take(&mut request.items);
                let mut emitted = 0usize;
                for source in sources {
                    if let Some(role) = source.text_message_role.as_deref() {
                        if let Some(raw) = self.encode_text_message_source(
                            protocol,
                            role,
                            source.text_object_wire.as_deref(),
                            &mut items,
                            diagnostics,
                            stats,
                        )? {
                            wire.insert_raw(source.wire.clone(), raw);
                            emitted += 1;
                            stats.wire_fields_emitted += 1;
                        }
                    } else if !items.is_empty() {
                        let discriminant = source.discriminant.as_deref().unwrap_or_default();
                        let raw = self.encode_item_stream(
                            protocol,
                            std::mem::take(&mut items),
                            source.item_field.as_deref(),
                            source.index_field.as_deref(),
                            discriminant,
                            &source.variants,
                            diagnostics,
                            stats,
                        )?;
                        wire.insert_raw(source.wire.clone(), raw);
                        emitted += 1;
                        stats.wire_fields_emitted += 1;
                    }
                }
                if !items.is_empty() {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Request,
                        field: rule.field.clone(),
                        message: "item streams encoder left unconsumed items".to_owned(),
                    });
                }
                if emitted == 0 && rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Request,
                        rule,
                    ));
                }
            }
            RuleOp::Path { path } | RuleOp::PeekPath { path } => {
                if let Some(raw) = encode_request_value(protocol, &rule.field, request)? {
                    insert_path_raw(wire, path, raw)?;
                    stats.wire_fields_emitted += 1;
                }
            }
            RuleOp::ToolChoice {
                wire: wire_key,
                shape,
            } => {
                if let Some(choice) = request.tool_choice.take() {
                    let raw =
                        encode_tool_choice_wire(protocol, *shape, choice, diagnostics, stats)?;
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
            RuleOp::ResponseFormat { shape } => {
                if let Some(format) = request.response_format.take() {
                    if encode_response_format_into(
                        protocol,
                        *shape,
                        format,
                        wire,
                        diagnostics,
                        stats,
                    )? {
                        stats.wire_fields_emitted += 1;
                    }
                }
            }
            RuleOp::Reasoning { shape } => {
                if let Some(reasoning) = request.reasoning.take() {
                    let wrote = match *shape {
                        ReasoningShape::Responses => encode_responses_reasoning(
                            protocol,
                            reasoning,
                            diagnostics,
                            wire,
                            stats,
                        )?,
                        ReasoningShape::OpenaiChat => {
                            encode_chat_reasoning(protocol, reasoning, diagnostics, wire)?
                        }
                        ReasoningShape::Anthropic => encode_anthropic_reasoning(
                            protocol,
                            reasoning,
                            diagnostics,
                            wire,
                            stats,
                        )?,
                        ReasoningShape::Gemini => {
                            encode_gemini_reasoning(protocol, reasoning, diagnostics, wire, stats)?
                        }
                    };
                    if wrote {
                        stats.wire_fields_emitted += 1;
                    }
                }
            }
            RuleOp::Rest
            | RuleOp::Content { .. }
            | RuleOp::ContentPath { .. }
            | RuleOp::ContentUrl { .. }
            | RuleOp::ConstWhen { .. }
            | RuleOp::TextList { .. }
            | RuleOp::PresenceEnum { .. }
            | RuleOp::EnumPath { .. }
            | RuleOp::ToolArguments { .. } => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction,
                    node: NodeKind::Request,
                    field: rule.field.clone(),
                    message: "table op is not valid on request fields".to_owned(),
                });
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
                preserve_wire: _,
                preserve_unknown: _,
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
            RuleOp::ItemList {
                wire: wire_key,
                discriminant,
                variants,
                default_node: _,
            } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Response,
                        field: rule.field.clone(),
                        message: "item list encoder is only supported for response items"
                            .to_owned(),
                    });
                }
                if !response.items.is_empty() {
                    let items = std::mem::take(&mut response.items);
                    let raw = self.encode_item_list(
                        protocol,
                        items,
                        discriminant,
                        variants,
                        diagnostics,
                        stats,
                    )?;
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
            RuleOp::ItemStream {
                wire: wire_key,
                item_field,
                index_field,
                discriminant,
                variants,
                default_node: _,
            } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Response,
                        field: rule.field.clone(),
                        message: "item stream encoder is only supported for response items"
                            .to_owned(),
                    });
                }
                if !response.items.is_empty() {
                    let items = std::mem::take(&mut response.items);
                    let raw = self.encode_item_stream(
                        protocol,
                        items,
                        item_field.as_deref(),
                        index_field.as_deref(),
                        discriminant,
                        variants,
                        diagnostics,
                        stats,
                    )?;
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
            RuleOp::ItemStreams { sources } => {
                if rule.field != "items" {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Response,
                        field: rule.field.clone(),
                        message: "item streams encoder is only supported for response items"
                            .to_owned(),
                    });
                }
                let mut items = std::mem::take(&mut response.items);
                let mut emitted = 0usize;
                for source in sources {
                    if let Some(role) = source.text_message_role.as_deref() {
                        if let Some(raw) = self.encode_text_message_source(
                            protocol,
                            role,
                            source.text_object_wire.as_deref(),
                            &mut items,
                            diagnostics,
                            stats,
                        )? {
                            wire.insert_raw(source.wire.clone(), raw);
                            emitted += 1;
                            stats.wire_fields_emitted += 1;
                        }
                    } else if !items.is_empty() {
                        let discriminant = source.discriminant.as_deref().unwrap_or_default();
                        let raw = self.encode_item_stream(
                            protocol,
                            std::mem::take(&mut items),
                            source.item_field.as_deref(),
                            source.index_field.as_deref(),
                            discriminant,
                            &source.variants,
                            diagnostics,
                            stats,
                        )?;
                        wire.insert_raw(source.wire.clone(), raw);
                        emitted += 1;
                        stats.wire_fields_emitted += 1;
                    }
                }
                if !items.is_empty() {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction,
                        node: NodeKind::Response,
                        field: rule.field.clone(),
                        message: "item streams encoder left unconsumed items".to_owned(),
                    });
                }
                if emitted == 0 && rule.required {
                    return Err(missing_required(
                        protocol,
                        direction,
                        NodeKind::Response,
                        rule,
                    ));
                }
            }
            RuleOp::Path { path } | RuleOp::PeekPath { path } => {
                if let Some(raw) = encode_response_value(protocol, &rule.field, response)? {
                    insert_path_raw(wire, path, raw)?;
                    stats.wire_fields_emitted += 1;
                }
            }
            RuleOp::EnumPath { path, values } => {
                if let Some(raw) = encode_response_value(protocol, &rule.field, response)? {
                    let wire_value = map_enum_encode(
                        protocol,
                        direction,
                        NodeKind::Response,
                        &rule.field,
                        &raw,
                        values,
                    )?;
                    insert_path_raw(wire, path, raw_string(&wire_value)?)?;
                    stats.wire_fields_emitted += 1;
                }
            }
            RuleOp::List { .. }
            | RuleOp::NestedList { .. }
            | RuleOp::PresenceEnum { .. }
            | RuleOp::Content { .. }
            | RuleOp::TextList { .. }
            | RuleOp::Flatten { .. }
            | RuleOp::StringMap { .. }
            | RuleOp::Rest
            | RuleOp::ContentPath { .. }
            | RuleOp::ContentUrl { .. }
            | RuleOp::ConstWhen { .. }
            | RuleOp::ToolArguments { .. }
            | RuleOp::ToolChoice { .. }
            | RuleOp::ResponseFormat { .. }
            | RuleOp::Reasoning { .. } => {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction,
                    node: NodeKind::Response,
                    field: rule.field.clone(),
                    message: "table op is not valid on response fields".to_owned(),
                });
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
            let discriminant_value = wire
                .get(discriminant)
                .and_then(|value| parse_optional_string(value));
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
                NodeKind::Message => {
                    Item::Message(self.decode_message_node(protocol, wire, diagnostics, stats)?)
                }
                NodeKind::ToolCall => Item::ToolCall(self.decode_tool_call_node(
                    protocol,
                    wire,
                    diagnostics,
                    stats,
                )?),
                NodeKind::ToolResult => Item::ToolResult(self.decode_tool_result_node(
                    protocol,
                    wire,
                    diagnostics,
                    stats,
                )?),
                NodeKind::Reasoning => Item::Reasoning(self.decode_reasoning_node(
                    protocol,
                    wire,
                    diagnostics,
                    stats,
                )?),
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
                tools.push(self.decode_tool_declaration_node(
                    protocol,
                    wrapper,
                    diagnostics,
                    stats,
                )?);
                continue;
            };
            let group_extensions =
                Extensions::from_entries(wrapper.into_extensions().into_entries());
            let inner_elements: Vec<Box<RawValue>> = serde_json::from_str(inner_raw.get())?;
            for inner in inner_elements {
                let inner_wire = WireObject::parse(inner.get().as_bytes())?;
                let mut declaration =
                    self.decode_tool_declaration_node(protocol, inner_wire, diagnostics, stats)?;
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
            let text = wire.take(text_key).ok_or_else(|| {
                ProtocolIrError::Schema(format!(
                    "{}: text list item missing {text_key}",
                    protocol.as_str()
                ))
            })?;
            texts.push(parse_string(
                protocol,
                Direction::Decode,
                NodeKind::Reasoning,
                text_key,
                &text,
            )?);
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
                return Err(missing_required(
                    protocol,
                    Direction::Decode,
                    NodeKind::Request,
                    rule,
                ));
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
                    let mut wire =
                        self.encode_message_node(protocol, message, diagnostics, stats)?;
                    if !wire.contains_key(discriminant) {
                        let wire_type = variants
                            .iter()
                            .find_map(|(kind, node)| {
                                (*node == NodeKind::Message).then(|| kind.clone())
                            })
                            .unwrap_or_else(|| "message".to_owned());
                        wire.insert_raw(discriminant.to_owned(), raw_string(&wire_type)?);
                        stats.wire_fields_emitted += 1;
                    }
                    wire
                }
                Item::Reasoning(reasoning) => {
                    let mut wire =
                        self.encode_reasoning_node(protocol, reasoning, diagnostics, stats)?;
                    if !wire.contains_key(discriminant) {
                        let wire_type = variants
                            .iter()
                            .find_map(|(kind, node)| {
                                (*node == NodeKind::Reasoning).then(|| kind.clone())
                            })
                            .unwrap_or_else(|| "reasoning".to_owned());
                        wire.insert_raw(discriminant.to_owned(), raw_string(&wire_type)?);
                        stats.wire_fields_emitted += 1;
                    }
                    wire
                }
                Item::ToolCall(call) => {
                    self.encode_tool_call_node(protocol, call, diagnostics, stats)?
                }
                Item::ToolResult(result) => {
                    self.encode_tool_result_node(protocol, result, diagnostics, stats)?
                }
                Item::Opaque {
                    payload,
                    extensions,
                    ..
                } => {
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

    fn encode_text_list(
        &self,
        texts: Vec<String>,
        text_key: &str,
        item_type: Option<&str>,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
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

    fn encode_string_map(
        &self,
        entries: Vec<(String, String)>,
    ) -> Result<Box<RawValue>, ProtocolIrError> {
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

    fn decode_message_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Message, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::Message)?;
        let mut message = Message::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        match rule.field.as_str() {
                            "role" => {
                                let role = parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::Message,
                                    "role",
                                    &raw,
                                )?;
                                message.role = Role::from_ir_name(&role);
                            }
                            "name" => {
                                message.name = Some(parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::Message,
                                    "name",
                                    &raw,
                                )?);
                            }
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::Message,
                                    field: field.to_owned(),
                                    message: "message decoder does not support field".to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::Content {
                    wire: key,
                    collapse: _,
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        message.content =
                            self.decode_content_value(protocol, &raw, diagnostics, stats)?;
                    }
                }
                RuleOp::Enum {
                    wire: key,
                    values,
                    preserve_wire: _,
                    preserve_unknown,
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let mapped = match map_enum_decode(
                            protocol,
                            Direction::Decode,
                            NodeKind::Message,
                            &rule.field,
                            &raw,
                            values,
                        ) {
                            Ok(mapped) => mapped,
                            Err(error) if *preserve_unknown => {
                                parse_optional_string(&raw).ok_or(error)?
                            }
                            Err(error) => return Err(error),
                        };
                        if rule.field == "role" {
                            message.role = Role::from_ir_name(&mapped);
                        } else {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Decode,
                                node: NodeKind::Message,
                                field: rule.field.clone(),
                                message: "message enum decoder does not support field".to_owned(),
                            });
                        }
                    }
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        message.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::Message,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Const { .. } | RuleOp::Unsupported { wire: None, .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::Message,
                        field: rule.field.clone(),
                        message: "message decoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in wire.into_extensions().into_entries() {
            stats.wire_fields_preserved += 1;
            message.extensions.insert_raw(key, raw);
        }
        Ok(message)
    }

    fn decode_content_part_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ContentPart, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::ContentPart)?;
        let mut part = ContentPart::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let string = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ContentPart,
                            &rule.field,
                            &raw,
                        )?;
                        match rule.field.as_str() {
                            "text" => part.text = Some(string),
                            "url" => part.url = Some(string),
                            "data" => part.data = Some(string),
                            "media_type" => part.media_type = Some(string),
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ContentPart,
                                    field: field.to_owned(),
                                    message: "content part decoder does not support field"
                                        .to_owned(),
                                });
                            }
                        }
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
                        let original = if *preserve_wire {
                            parse_optional_string(&raw)
                        } else {
                            None
                        };
                        let mapped = match map_enum_decode(
                            protocol,
                            Direction::Decode,
                            NodeKind::ContentPart,
                            &rule.field,
                            &raw,
                            values,
                        ) {
                            Ok(mapped) => mapped,
                            Err(error) if *preserve_unknown => original.clone().ok_or(error)?,
                            Err(error) => return Err(error),
                        };
                        part.kind = ContentPartKind::from_ir_name(&mapped);
                        if let Some(original) = original {
                            part.extensions
                                .insert_raw(key.clone(), raw_string(&original)?);
                        }
                    }
                }
                RuleOp::Path { path } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        let string = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ContentPart,
                            &rule.field,
                            &raw,
                        )?;
                        match rule.field.as_str() {
                            "text" => part.text = Some(string),
                            "url" => part.url = Some(string),
                            "data" => part.data = Some(string),
                            "media_type" => part.media_type = Some(string),
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ContentPart,
                                    field: field.to_owned(),
                                    message: "content part path decoder does not support field"
                                        .to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::ContentUrl { path } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        let string = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ContentPart,
                            "url",
                            &raw,
                        )?;
                        if let Some((media_type, data)) = parse_data_uri(&string) {
                            part.media_type = media_type;
                            part.data = Some(data);
                        } else {
                            part.url = Some(string);
                        }
                    }
                }
                RuleOp::ConstWhen { .. } => {}
                RuleOp::PresenceEnum { values, default } => {
                    let mut kind = default.as_str();
                    for (wire_field, mapped_kind) in values {
                        if wire.contains_key(wire_field) {
                            kind = mapped_kind.as_str();
                            break;
                        }
                    }
                    part.kind = ContentPartKind::from_ir_name(kind);
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        part.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::ContentPart,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Const { .. } | RuleOp::Unsupported { wire: None, .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::ContentPart,
                        field: rule.field.clone(),
                        message: "content part decoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in wire.into_extensions().into_entries() {
            stats.wire_fields_preserved += 1;
            part.extensions.insert_raw(key, raw);
        }
        Ok(part)
    }

    fn decode_tool_declaration_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ToolDeclaration, ProtocolIrError> {
        let rules =
            self.registry
                .node_rules(protocol, Direction::Decode, NodeKind::ToolDeclaration)?;
        let mut declaration = ToolDeclaration::default();
        let mut has_rest = false;
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let string = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolDeclaration,
                            &rule.field,
                            &raw,
                        )?;
                        match rule.field.as_str() {
                            "kind" => declaration.kind = ToolKind::from_ir_name(&string),
                            "name" => declaration.name = Some(string),
                            "description" => declaration.description = Some(string),
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ToolDeclaration,
                                    field: field.to_owned(),
                                    message: "tool declaration decoder does not support field"
                                        .to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::Rest => has_rest = true,
                RuleOp::Path { path } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        let string = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolDeclaration,
                            &rule.field,
                            &raw,
                        )?;
                        match rule.field.as_str() {
                            "kind" => declaration.kind = ToolKind::from_ir_name(&string),
                            "name" => declaration.name = Some(string),
                            "description" => declaration.description = Some(string),
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ToolDeclaration,
                                    field: field.to_owned(),
                                    message: "tool declaration path decoder does not support field"
                                        .to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        declaration.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolDeclaration,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Const { .. } | RuleOp::Unsupported { wire: None, .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::ToolDeclaration,
                        field: rule.field.clone(),
                        message: "tool declaration decoder encountered unsupported table op"
                            .to_owned(),
                    });
                }
            }
        }
        if has_rest {
            let remaining = wire.into_extensions();
            if !remaining.is_empty() {
                let object = WireObject::from_entries(remaining.into_entries());
                stats.wire_fields_preserved += object.len();
                declaration.payload = Some(raw_from_serialize(&object)?);
            }
        } else {
            for (key, raw) in wire.into_extensions().into_entries() {
                stats.wire_fields_preserved += 1;
                declaration.extensions.insert_raw(key, raw);
            }
        }
        Ok(declaration)
    }

    fn decode_tool_call_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ToolCall, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::ToolCall)?;
        let mut call = ToolCall::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        match rule.field.as_str() {
                            "id" => {
                                call.id = parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolCall,
                                    "id",
                                    &raw,
                                )?;
                            }
                            "name" => {
                                call.name = parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolCall,
                                    "name",
                                    &raw,
                                )?;
                            }
                            "namespace" => {
                                call.namespace = Some(parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolCall,
                                    "namespace",
                                    &raw,
                                )?);
                            }
                            "arguments" => call.arguments = Some(raw),
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ToolCall,
                                    field: field.to_owned(),
                                    message: "tool call decoder does not support field".to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::Enum {
                    wire: key,
                    values,
                    preserve_wire,
                    preserve_unknown: _,
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let original = if *preserve_wire {
                            parse_optional_string(&raw)
                        } else {
                            None
                        };
                        let mapped = map_enum_decode(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolCall,
                            &rule.field,
                            &raw,
                            values,
                        )?;
                        if rule.field == "kind" {
                            call.kind = ToolKind::from_ir_name(&mapped);
                        }
                        if let Some(original) = original {
                            call.extensions
                                .insert_raw(key.clone(), raw_string(&original)?);
                        }
                    }
                }
                RuleOp::Path { path } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        match rule.field.as_str() {
                            "id" => {
                                call.id = parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolCall,
                                    "id",
                                    &raw,
                                )?;
                            }
                            "name" => {
                                call.name = parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolCall,
                                    "name",
                                    &raw,
                                )?;
                            }
                            "namespace" => {
                                call.namespace = Some(parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolCall,
                                    "namespace",
                                    &raw,
                                )?);
                            }
                            "arguments" => {
                                call.arguments = Some(normalize_tool_arguments_decode(raw))
                            }
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ToolCall,
                                    field: field.to_owned(),
                                    message: "tool call path decoder does not support field"
                                        .to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::ToolArguments { path, .. } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        call.arguments = Some(normalize_tool_arguments_decode(raw));
                    }
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        call.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolCall,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Const { .. } | RuleOp::Unsupported { wire: None, .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::ToolCall,
                        field: rule.field.clone(),
                        message: "tool call decoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in wire.into_extensions().into_entries() {
            stats.wire_fields_preserved += 1;
            call.extensions.insert_raw(key, raw);
        }
        Ok(call)
    }

    fn decode_tool_result_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<ToolResult, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::ToolResult)?;
        let mut result = ToolResult::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        match rule.field.as_str() {
                            "call_id" => {
                                result.call_id = parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolResult,
                                    "call_id",
                                    &raw,
                                )?;
                            }
                            "name" => {
                                result.name = Some(parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolResult,
                                    "name",
                                    &raw,
                                )?);
                            }
                            "is_error" => {
                                result.is_error = parse_bool(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolResult,
                                    "is_error",
                                    &raw,
                                )?;
                            }
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ToolResult,
                                    field: field.to_owned(),
                                    message: "tool result decoder does not support field"
                                        .to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::Enum {
                    wire: key,
                    values,
                    preserve_wire,
                    preserve_unknown: _,
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let original = if *preserve_wire {
                            parse_optional_string(&raw)
                        } else {
                            None
                        };
                        let mapped = map_enum_decode(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolResult,
                            &rule.field,
                            &raw,
                            values,
                        )?;
                        if rule.field == "kind" {
                            result.kind = ToolKind::from_ir_name(&mapped);
                        }
                        if let Some(original) = original {
                            result
                                .extensions
                                .insert_raw(key.clone(), raw_string(&original)?);
                        }
                    }
                }
                RuleOp::Content {
                    wire: key,
                    collapse: _,
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        result.content =
                            self.decode_content_value(protocol, &raw, diagnostics, stats)?;
                    }
                }
                RuleOp::ContentPath { path, .. } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        result.content =
                            self.decode_content_value(protocol, &raw, diagnostics, stats)?;
                    }
                }
                RuleOp::Path { path } => {
                    if let Some(raw) = take_path(&mut wire, path, stats)? {
                        match rule.field.as_str() {
                            "call_id" => {
                                result.call_id = parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolResult,
                                    "call_id",
                                    &raw,
                                )?;
                            }
                            "name" => {
                                result.name = Some(parse_string(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolResult,
                                    "name",
                                    &raw,
                                )?);
                            }
                            "is_error" => {
                                result.is_error = parse_bool(
                                    protocol,
                                    Direction::Decode,
                                    NodeKind::ToolResult,
                                    "is_error",
                                    &raw,
                                )?;
                            }
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::ToolResult,
                                    field: field.to_owned(),
                                    message: "tool result path decoder does not support field"
                                        .to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        result.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolResult,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Const { .. } | RuleOp::Unsupported { wire: None, .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::ToolResult,
                        field: rule.field.clone(),
                        message: "tool result decoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in wire.into_extensions().into_entries() {
            stats.wire_fields_preserved += 1;
            result.extensions.insert_raw(key, raw);
        }
        Ok(result)
    }

    fn decode_reasoning_node(
        &self,
        protocol: ProtocolId,
        mut wire: WireObject,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<Reasoning, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Decode, NodeKind::Reasoning)?;
        let mut reasoning = Reasoning::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let string = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::Reasoning,
                            &rule.field,
                            &raw,
                        )?;
                        match rule.field.as_str() {
                            "id" => reasoning.id = Some(string),
                            "encrypted_content" => reasoning.encrypted_content = Some(string),
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::Reasoning,
                                    field: field.to_owned(),
                                    message: "reasoning decoder does not support field".to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::TextList {
                    wire: key,
                    text_key,
                    ..
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        let texts = self.decode_text_list(protocol, &raw, text_key, diagnostics)?;
                        match rule.field.as_str() {
                            "summary" => reasoning.summary = texts,
                            "content" => reasoning.content = texts,
                            field => {
                                return Err(ProtocolIrError::InvalidFieldValue {
                                    protocol,
                                    direction: Direction::Decode,
                                    node: NodeKind::Reasoning,
                                    field: field.to_owned(),
                                    message: "reasoning text list field is not supported"
                                        .to_owned(),
                                });
                            }
                        }
                    }
                }
                RuleOp::Rest => {
                    let remaining = wire.into_extensions();
                    if !remaining.is_empty() {
                        let object = WireObject::from_entries(remaining.into_entries());
                        stats.wire_fields_preserved += object.len();
                        reasoning.opaque = Some(raw_from_serialize(&object)?);
                    }
                    wire = WireObject::default();
                }
                RuleOp::Unsupported {
                    reason,
                    wire: Some(key),
                } => {
                    if let Some(raw) = wire.take(key) {
                        stats.wire_fields_consumed += 1;
                        reasoning.extensions.insert_raw(key.clone(), raw);
                        diagnostics.push(ConversionDiagnostic::new(
                            protocol,
                            Direction::Decode,
                            NodeKind::Reasoning,
                            &rule.field,
                            DiagnosticKind::UnsupportedField,
                            reason,
                        ));
                    }
                }
                RuleOp::Const { .. } | RuleOp::Unsupported { wire: None, .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::Reasoning,
                        field: rule.field.clone(),
                        message: "reasoning decoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in wire.into_extensions().into_entries() {
            stats.wire_fields_preserved += 1;
            reasoning.extensions.insert_raw(key, raw);
        }
        Ok(reasoning)
    }

    fn encode_message_node(
        &self,
        protocol: ProtocolId,
        mut message: Message,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::Message)?;
        self.collect_node_unsupported_diagnostics(
            protocol,
            NodeKind::Message,
            &rules,
            |field| message_field_present(&message, field),
            diagnostics,
        );
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => match rule.field.as_str() {
                    "role" => {
                        wire.insert_raw(key.clone(), raw_string(message.role.as_ir_name())?);
                        stats.wire_fields_emitted += 1;
                    }
                    "name" => {
                        if let Some(name) = &message.name {
                            wire.insert_raw(key.clone(), raw_string(name)?);
                            stats.wire_fields_emitted += 1;
                        } else if rule.required {
                            return Err(missing_required(
                                protocol,
                                Direction::Encode,
                                NodeKind::Message,
                                rule,
                            ));
                        }
                    }
                    field => {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction: Direction::Encode,
                            node: NodeKind::Message,
                            field: field.to_owned(),
                            message: "message encoder does not support field".to_owned(),
                        });
                    }
                },
                RuleOp::Content {
                    wire: key,
                    collapse,
                } => {
                    let content = std::mem::take(&mut message.content);
                    if content.is_empty() {
                        if rule.required {
                            let raw =
                                self.encode_content_value(protocol, content, diagnostics, stats)?;
                            wire.insert_raw(key.clone(), raw);
                            stats.wire_fields_emitted += 1;
                        }
                    } else {
                        let raw = if *collapse
                            && content.len() == 1
                            && content[0].kind == ContentPartKind::Text
                            && content[0].extensions.is_empty()
                        {
                            if let Some(text) = content[0].text.as_deref() {
                                raw_string(text)?
                            } else {
                                self.encode_content_value(protocol, content, diagnostics, stats)?
                            }
                        } else {
                            self.encode_content_value(protocol, content, diagnostics, stats)?
                        };
                        wire.insert_raw(key.clone(), raw);
                        stats.wire_fields_emitted += 1;
                    }
                }
                RuleOp::Enum {
                    wire: key,
                    values,
                    preserve_unknown,
                    ..
                } => {
                    let value = match rule.field.as_str() {
                        "role" => message.role.as_ir_name(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::Message,
                                field: field.to_owned(),
                                message: "message enum encoder does not support field".to_owned(),
                            });
                        }
                    };
                    let wire_value = match map_enum_encode(
                        protocol,
                        Direction::Encode,
                        NodeKind::Message,
                        &rule.field,
                        &raw_string(value)?,
                        values,
                    ) {
                        Ok(value) => value,
                        Err(_error) if *preserve_unknown => value.to_owned(),
                        Err(error) => return Err(error),
                    };
                    wire.insert_raw(key.clone(), raw_string(&wire_value)?);
                    stats.wire_fields_emitted += 1;
                }
                RuleOp::Unsupported { .. } | RuleOp::Const { .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Encode,
                        node: NodeKind::Message,
                        field: rule.field.clone(),
                        message: "message encoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in message.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_content_part_node(
        &self,
        protocol: ProtocolId,
        part: ContentPart,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::ContentPart)?;
        self.collect_node_unsupported_diagnostics(
            protocol,
            NodeKind::ContentPart,
            &rules,
            |field| content_part_field_present(&part, field),
            diagnostics,
        );
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    let value = match rule.field.as_str() {
                        "text" => part.text.as_deref(),
                        "url" => part.url.as_deref(),
                        "data" => part.data.as_deref(),
                        "media_type" => part.media_type.as_deref(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ContentPart,
                                field: field.to_owned(),
                                message: "content part encoder does not support field".to_owned(),
                            });
                        }
                    };
                    if let Some(value) = value {
                        wire.insert_raw(key.clone(), raw_string(value)?);
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ContentPart,
                            rule,
                        ));
                    }
                }
                RuleOp::Enum {
                    wire: key,
                    values,
                    preserve_unknown,
                    ..
                } => {
                    let kind = part.kind.as_ir_name();
                    let wire_value = match map_enum_encode(
                        protocol,
                        Direction::Encode,
                        NodeKind::ContentPart,
                        &rule.field,
                        &raw_string(kind)?,
                        values,
                    ) {
                        Ok(value) => value,
                        Err(_error) if *preserve_unknown => kind.to_owned(),
                        Err(error) => return Err(error),
                    };
                    wire.insert_raw(key.clone(), raw_string(&wire_value)?);
                    stats.wire_fields_emitted += 1;
                }
                RuleOp::Path { path } => {
                    let value = match rule.field.as_str() {
                        "text" => part.text.as_deref(),
                        "url" => part.url.as_deref(),
                        "data" => part.data.as_deref(),
                        "media_type" => part.media_type.as_deref(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ContentPart,
                                field: field.to_owned(),
                                message: "content part path encoder does not support field"
                                    .to_owned(),
                            });
                        }
                    };
                    if let Some(value) = value {
                        insert_path_raw(&mut wire, path, raw_string(value)?)?;
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ContentPart,
                            rule,
                        ));
                    }
                }
                RuleOp::PresenceEnum { .. } => {}
                RuleOp::ContentUrl { path } => {
                    let value = if let Some(url) = part.url.as_deref() {
                        Some(url.to_owned())
                    } else {
                        part.data.as_deref().map(|data| {
                            let media_type = part
                                .media_type
                                .as_deref()
                                .unwrap_or("application/octet-stream");
                            format!("data:{media_type};base64,{data}")
                        })
                    };
                    if let Some(value) = value {
                        insert_path_raw(&mut wire, path, raw_string(&value)?)?;
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ContentPart,
                            rule,
                        ));
                    }
                }
                RuleOp::ConstWhen {
                    path,
                    present_field,
                    value,
                } => {
                    if content_part_field_present(&part, present_field) {
                        insert_path_raw(&mut wire, path, raw_string(value)?)?;
                        stats.wire_fields_emitted += 1;
                    }
                }
                RuleOp::Unsupported { .. } | RuleOp::Const { .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Encode,
                        node: NodeKind::ContentPart,
                        field: rule.field.clone(),
                        message: "content part encoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in part.extensions.into_entries() {
            merge_extension_field(&mut wire, key, raw)?;
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_tool_declaration_node(
        &self,
        protocol: ProtocolId,
        mut declaration: ToolDeclaration,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules =
            self.registry
                .node_rules(protocol, Direction::Encode, NodeKind::ToolDeclaration)?;
        self.collect_node_unsupported_diagnostics(
            protocol,
            NodeKind::ToolDeclaration,
            &rules,
            |field| tool_declaration_field_present(&declaration, field),
            diagnostics,
        );
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    let mut value = match rule.field.as_str() {
                        "kind" => Some(declaration.kind.as_ir_name()),
                        "name" => declaration.name.clone(),
                        "description" => declaration.description.clone(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ToolDeclaration,
                                field: field.to_owned(),
                                message: "tool declaration encoder does not support field"
                                    .to_owned(),
                            });
                        }
                    };
                    if rule
                        .omit_when
                        .as_deref()
                        .is_some_and(|omit| value.as_deref() == Some(omit))
                    {
                        value = None;
                    }
                    if let Some(value) = value {
                        wire.insert_raw(key.clone(), raw_string(&value)?);
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ToolDeclaration,
                            rule,
                        ));
                    }
                }
                RuleOp::Rest => {
                    if let Some(payload) = declaration.payload.take() {
                        let object = WireObject::parse(payload.get().as_bytes())?;
                        for (key, raw) in object.into_extensions().into_entries() {
                            merge_extension_field(&mut wire, key, raw)?;
                            stats.wire_fields_preserved += 1;
                        }
                    }
                }
                RuleOp::Path { path } => {
                    let mut value = match rule.field.as_str() {
                        "kind" => Some(declaration.kind.as_ir_name()),
                        "name" => declaration.name.clone(),
                        "description" => declaration.description.clone(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ToolDeclaration,
                                field: field.to_owned(),
                                message: "tool declaration path encoder does not support field"
                                    .to_owned(),
                            });
                        }
                    };
                    if rule
                        .omit_when
                        .as_deref()
                        .is_some_and(|omit| value.as_deref() == Some(omit))
                    {
                        value = None;
                    }
                    if let Some(value) = value {
                        insert_path_raw(&mut wire, path, raw_string(&value)?)?;
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ToolDeclaration,
                            rule,
                        ));
                    }
                }
                RuleOp::Unsupported { .. } | RuleOp::Const { .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Encode,
                        node: NodeKind::ToolDeclaration,
                        field: rule.field.clone(),
                        message: "tool declaration encoder encountered unsupported table op"
                            .to_owned(),
                    });
                }
            }
        }
        for (key, raw) in declaration.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_tool_call_node(
        &self,
        protocol: ProtocolId,
        mut call: ToolCall,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::ToolCall)?;
        self.collect_node_unsupported_diagnostics(
            protocol,
            NodeKind::ToolCall,
            &rules,
            |field| tool_call_field_present(&call, field),
            diagnostics,
        );
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    let raw = match rule.field.as_str() {
                        "id" => Some(raw_string(&call.id)?),
                        "name" => Some(raw_string(&call.name)?),
                        "namespace" => call
                            .namespace
                            .as_ref()
                            .map(|value| raw_string(value))
                            .transpose()?,
                        "arguments" => call.arguments.take(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ToolCall,
                                field: field.to_owned(),
                                message: "tool call encoder does not support field".to_owned(),
                            });
                        }
                    };
                    if let Some(raw) = raw {
                        wire.insert_raw(key.clone(), raw);
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ToolCall,
                            rule,
                        ));
                    }
                }
                RuleOp::Enum {
                    wire: key, values, ..
                } => {
                    let kind = call.kind.as_ir_name();
                    let wire_value = map_enum_encode(
                        protocol,
                        Direction::Encode,
                        NodeKind::ToolCall,
                        &rule.field,
                        &raw_string(&kind)?,
                        values,
                    )?;
                    wire.insert_raw(key.clone(), raw_string(&wire_value)?);
                    stats.wire_fields_emitted += 1;
                }
                RuleOp::ToolArguments {
                    path,
                    wire_shape,
                    malformed_wrapper_field,
                } => {
                    let raw = match rule.field.as_str() {
                        "arguments" => call.arguments.take(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ToolCall,
                                field: field.to_owned(),
                                message: "tool arguments encoder does not support field".to_owned(),
                            });
                        }
                    };
                    if let Some(raw) = raw {
                        let encoded = encode_tool_arguments(
                            raw,
                            *wire_shape,
                            malformed_wrapper_field.as_deref(),
                        )?;
                        insert_path_raw(&mut wire, path, encoded)?;
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ToolCall,
                            rule,
                        ));
                    }
                }
                RuleOp::Path { path } => {
                    let raw = match rule.field.as_str() {
                        "id" => {
                            if call.id.is_empty() && rule.omit_when.as_deref() == Some("") {
                                None
                            } else {
                                Some(raw_string(&call.id)?)
                            }
                        }
                        "name" => Some(raw_string(&call.name)?),
                        "namespace" => call
                            .namespace
                            .as_ref()
                            .map(|value| raw_string(value))
                            .transpose()?,
                        "arguments" => call.arguments.take(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ToolCall,
                                field: field.to_owned(),
                                message: "tool call path encoder does not support field".to_owned(),
                            });
                        }
                    };
                    if let Some(raw) = raw {
                        insert_path_raw(&mut wire, path, raw)?;
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ToolCall,
                            rule,
                        ));
                    }
                }
                RuleOp::Unsupported { .. } | RuleOp::Const { .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Encode,
                        node: NodeKind::ToolCall,
                        field: rule.field.clone(),
                        message: "tool call encoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in call.extensions.into_entries() {
            merge_extension_field(&mut wire, key, raw)?;
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_tool_result_node(
        &self,
        protocol: ProtocolId,
        mut result: ToolResult,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::ToolResult)?;
        self.collect_node_unsupported_diagnostics(
            protocol,
            NodeKind::ToolResult,
            &rules,
            |field| tool_result_field_present(&result, field),
            diagnostics,
        );
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    let raw = match rule.field.as_str() {
                        "call_id" => Some(raw_string(&result.call_id)?),
                        "name" => result
                            .name
                            .as_ref()
                            .map(|value| raw_string(value))
                            .transpose()?,
                        "is_error" => {
                            if result.is_error {
                                Some(raw_from_serialize(&true)?)
                            } else {
                                None
                            }
                        }
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ToolResult,
                                field: field.to_owned(),
                                message: "tool result encoder does not support field".to_owned(),
                            });
                        }
                    };
                    if let Some(raw) = raw {
                        wire.insert_raw(key.clone(), raw);
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ToolResult,
                            rule,
                        ));
                    }
                }
                RuleOp::Enum {
                    wire: key, values, ..
                } => {
                    let kind = result.kind.as_ir_name();
                    let wire_value = map_enum_encode(
                        protocol,
                        Direction::Encode,
                        NodeKind::ToolResult,
                        &rule.field,
                        &raw_string(&kind)?,
                        values,
                    )?;
                    wire.insert_raw(key.clone(), raw_string(&wire_value)?);
                    stats.wire_fields_emitted += 1;
                }
                RuleOp::Content {
                    wire: key,
                    collapse,
                } => {
                    let content = std::mem::take(&mut result.content);
                    let raw = if *collapse
                        && content.len() == 1
                        && content[0].kind == ContentPartKind::Text
                        && content[0].extensions.is_empty()
                    {
                        if let Some(text) = content[0].text.as_deref() {
                            raw_string(text)?
                        } else {
                            self.encode_content_value(protocol, content, diagnostics, stats)?
                        }
                    } else {
                        self.encode_content_value(protocol, content, diagnostics, stats)?
                    };
                    wire.insert_raw(key.clone(), raw);
                    stats.wire_fields_emitted += 1;
                }
                RuleOp::ContentPath { path, collapse } => {
                    let content = std::mem::take(&mut result.content);
                    let raw = if *collapse
                        && content.len() == 1
                        && content[0].kind == ContentPartKind::Text
                        && content[0].extensions.is_empty()
                    {
                        if let Some(text) = content[0].text.as_deref() {
                            raw_string(text)?
                        } else {
                            self.encode_content_value(protocol, content, diagnostics, stats)?
                        }
                    } else {
                        self.encode_content_value(protocol, content, diagnostics, stats)?
                    };
                    insert_path_raw(&mut wire, path, raw)?;
                    stats.wire_fields_emitted += 1;
                }
                RuleOp::Path { path } => {
                    let raw = match rule.field.as_str() {
                        "call_id" => {
                            if result.call_id.is_empty() && rule.omit_when.as_deref() == Some("") {
                                None
                            } else {
                                Some(raw_string(&result.call_id)?)
                            }
                        }
                        "name" => result
                            .name
                            .as_ref()
                            .map(|value| raw_string(value))
                            .transpose()?,
                        "is_error" => {
                            if result.is_error {
                                Some(serde_json::value::to_raw_value(&true)?)
                            } else {
                                None
                            }
                        }
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::ToolResult,
                                field: field.to_owned(),
                                message: "tool result path encoder does not support field"
                                    .to_owned(),
                            });
                        }
                    };
                    if let Some(raw) = raw {
                        insert_path_raw(&mut wire, path, raw)?;
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::ToolResult,
                            rule,
                        ));
                    }
                }
                RuleOp::Unsupported { .. } | RuleOp::Const { .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Encode,
                        node: NodeKind::ToolResult,
                        field: rule.field.clone(),
                        message: "tool result encoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in result.extensions.into_entries() {
            merge_extension_field(&mut wire, key, raw)?;
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
    }

    fn encode_reasoning_node(
        &self,
        protocol: ProtocolId,
        mut reasoning: Reasoning,
        diagnostics: &mut Vec<ConversionDiagnostic>,
        stats: &mut EngineStats,
    ) -> Result<WireObject, ProtocolIrError> {
        let rules = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::Reasoning)?;
        self.collect_node_unsupported_diagnostics(
            protocol,
            NodeKind::Reasoning,
            &rules,
            |field| reasoning_field_present(&reasoning, field),
            diagnostics,
        );
        let mut wire = WireObject::default();
        for rule in &rules.rules {
            match &rule.op {
                RuleOp::Direct { wire: key } => {
                    let value = match rule.field.as_str() {
                        "id" => reasoning.id.clone(),
                        "encrypted_content" => reasoning.encrypted_content.clone(),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::Reasoning,
                                field: field.to_owned(),
                                message: "reasoning encoder does not support field".to_owned(),
                            });
                        }
                    };
                    if let Some(value) = value {
                        wire.insert_raw(key.clone(), raw_string(&value)?);
                        stats.wire_fields_emitted += 1;
                    } else if rule.required {
                        return Err(missing_required(
                            protocol,
                            Direction::Encode,
                            NodeKind::Reasoning,
                            rule,
                        ));
                    }
                }
                RuleOp::TextList {
                    wire: key,
                    text_key,
                    item_type,
                } => {
                    let texts = match rule.field.as_str() {
                        "summary" => std::mem::take(&mut reasoning.summary),
                        "content" => std::mem::take(&mut reasoning.content),
                        field => {
                            return Err(ProtocolIrError::InvalidFieldValue {
                                protocol,
                                direction: Direction::Encode,
                                node: NodeKind::Reasoning,
                                field: field.to_owned(),
                                message: "reasoning text list field is not supported".to_owned(),
                            });
                        }
                    };
                    if !texts.is_empty() {
                        let raw = self.encode_text_list(texts, text_key, item_type.as_deref())?;
                        wire.insert_raw(key.clone(), raw);
                        stats.wire_fields_emitted += 1;
                    }
                }
                RuleOp::Rest => {
                    if let Some(opaque) = reasoning.opaque.take() {
                        let object = WireObject::parse(opaque.get().as_bytes())?;
                        for (key, raw) in object.into_extensions().into_entries() {
                            wire.insert_raw(key, raw);
                            stats.wire_fields_preserved += 1;
                        }
                    }
                }
                RuleOp::Unsupported { .. } | RuleOp::Const { .. } => {}
                _ => {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Encode,
                        node: NodeKind::Reasoning,
                        field: rule.field.clone(),
                        message: "reasoning encoder encountered unsupported table op".to_owned(),
                    });
                }
            }
        }
        for (key, raw) in reasoning.extensions.into_entries() {
            wire.insert_raw(key, raw);
            stats.wire_fields_preserved += 1;
        }
        Ok(wire)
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
                    if rules.explicit_rule(field).is_none()
                        && !rules.has_explicit_unsupported(field)
                        && field_present(field)
                    {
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
                    let content_raw = object.take(object_wire).unwrap_or_else(|| {
                        serde_json::value::to_raw_value(&Vec::<serde_json::Value>::new())
                            .expect("empty array raw value")
                    });
                    message_extensions =
                        Extensions::from_entries(object.into_extensions().into_entries());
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
                        message: "text message source must be an object, string or content array"
                            .to_owned(),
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
        let raw = if content.len() == 1
            && content[0].kind == ContentPartKind::Text
            && content[0].extensions.is_empty()
        {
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
            let source_raw = item_raw
                .as_deref()
                .map(|raw| raw.get())
                .unwrap_or(element.get());
            let mut source = WireObject::parse(source_raw.as_bytes())?;
            let discriminant_value = source
                .get(discriminant)
                .and_then(|value| parse_optional_string(value));
            let variant = discriminant_value
                .as_deref()
                .and_then(|key| variants.get(key));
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
                            let kind = block_wire
                                .get(&content.discriminant)
                                .and_then(|value| parse_optional_string(value));
                            let embedded_node = kind
                                .as_deref()
                                .and_then(|key| content.variants.get(key))
                                .copied()
                                .or_else(|| {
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
                    items.push(self.decode_stream_item_node(
                        protocol,
                        embedded_node,
                        embedded_wire,
                        diagnostics,
                        stats,
                    )?);
                }
            }
            for (content_node, block) in content_extracted {
                let block_wire = WireObject::parse(block.get().as_bytes())?;
                items.push(self.decode_stream_item_node(
                    protocol,
                    content_node,
                    block_wire,
                    diagnostics,
                    stats,
                )?);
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
            NodeKind::Message => Ok(Item::Message(self.decode_message_node(
                protocol,
                wire,
                diagnostics,
                stats,
            )?)),
            NodeKind::ToolCall => Ok(Item::ToolCall(self.decode_tool_call_node(
                protocol,
                wire,
                diagnostics,
                stats,
            )?)),
            NodeKind::ToolResult => Ok(Item::ToolResult(self.decode_tool_result_node(
                protocol,
                wire,
                diagnostics,
                stats,
            )?)),
            NodeKind::Reasoning => Ok(Item::Reasoning(self.decode_reasoning_node(
                protocol,
                wire,
                diagnostics,
                stats,
            )?)),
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
                    let mut wire =
                        self.encode_message_node(protocol, message, diagnostics, stats)?;
                    if let Some((_, spec)) = variants.iter().find(|(_, spec)| {
                        spec.wrap.as_ref().is_some_and(|wrap| {
                            wrap.inject.get("role").and_then(|value| value.as_str())
                                == Some(role.as_str())
                        })
                    }) {
                        let wrap = spec.wrap.as_ref().expect("wrap checked");
                        let content_raw = wire.take(&wrap.wire_field).ok_or_else(|| {
                            ProtocolIrError::Schema(format!(
                                "{}: wrapped message produced no {} field",
                                protocol.as_str(),
                                wrap.wire_field
                            ))
                        })?;
                        let mut block_elements: Vec<Box<RawValue>> =
                            serde_json::from_str(content_raw.get())?;
                        if block_elements.len() != 1 {
                            return Err(ProtocolIrError::Schema(format!(
                                "{}: wrapped message must produce exactly one content block",
                                protocol.as_str()
                            )));
                        }
                        let block_wire =
                            WireObject::parse(block_elements.remove(0).get().as_bytes())?;
                        self.push_stream_element(
                            &mut elements,
                            block_wire,
                            item_field,
                            index_field,
                        )?;
                        continue;
                    }
                    let discriminant_value = wire
                        .get(discriminant)
                        .and_then(|value| parse_optional_string(value));
                    if let Some(spec) = discriminant_value
                        .as_deref()
                        .and_then(|key| variants.get(key))
                    {
                        for embedded in &spec.embedded {
                            let mut encoded_children = Vec::new();
                            while queue
                                .front()
                                .is_some_and(|next| item_matches_node(next, embedded.node))
                            {
                                let child = queue.pop_front().expect("front checked");
                                let child_wire = self.encode_embedded_item_node(
                                    protocol,
                                    embedded.node,
                                    child,
                                    diagnostics,
                                    stats,
                                )?;
                                encoded_children.push(raw_from_serialize(&child_wire)?);
                            }
                            if !encoded_children.is_empty() {
                                wire.insert_raw(
                                    embedded.wire.clone(),
                                    raw_from_serialize(&encoded_children)?,
                                );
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
                                    && !content
                                        .presence_variants
                                        .values()
                                        .any(|node| *node == next_node)
                                {
                                    break;
                                }
                                let child = queue.pop_front().expect("front checked");
                                let block = self.encode_embedded_item_node(
                                    protocol,
                                    next_node,
                                    child,
                                    diagnostics,
                                    stats,
                                )?;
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
                    if let Some((variant_key, content)) =
                        find_content_parent(variants, NodeKind::ToolResult)
                    {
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
                        let wire =
                            self.encode_tool_result_node(protocol, result, diagnostics, stats)?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                    }
                }
                Item::Reasoning(reasoning) => {
                    if let Some((variant_key, content)) =
                        find_content_parent(variants, NodeKind::Reasoning)
                    {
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
                        let wire =
                            self.encode_reasoning_node(protocol, reasoning, diagnostics, stats)?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                    }
                }
                Item::Opaque {
                    payload,
                    extensions,
                    ..
                } => {
                    let mut wire = WireObject::parse(payload.get().as_bytes())?;
                    for (key, raw) in extensions.into_entries() {
                        wire.insert_raw(key, raw);
                        stats.wire_fields_preserved += 1;
                    }
                    self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                }
                Item::ToolCall(call) => {
                    if let Some((variant_key, content)) =
                        find_content_parent(variants, NodeKind::ToolCall)
                    {
                        let wire = self.encode_content_parent_message(
                            protocol,
                            variant_key,
                            content,
                            Item::ToolCall(call),
                            &mut queue,
                            diagnostics,
                            stats,
                        )?;
                        self.push_stream_element(&mut elements, wire, item_field, index_field)?;
                        continue;
                    }
                    if variants
                        .values()
                        .any(|spec| spec.node == NodeKind::ToolCall)
                    {
                        let wire =
                            self.encode_tool_call_node(protocol, call, diagnostics, stats)?;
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
                    let embedded_wire = variants
                        .get(&variant_key)
                        .expect("variant key from iterator")
                        .embedded[embedded_index]
                        .wire
                        .clone();
                    let mut wire = WireObject::default();
                    wire.insert_raw(discriminant.to_owned(), raw_string(&variant_key)?);
                    let mut encoded_calls = Vec::with_capacity(calls.len());
                    for call in calls {
                        let call_wire =
                            self.encode_tool_call_node(protocol, call, diagnostics, stats)?;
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
        if let Ok(rules) = self
            .registry
            .node_rules(protocol, Direction::Encode, NodeKind::Message)
        {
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
        let first_node = item_node_kind(&first).ok_or_else(|| {
            ProtocolIrError::Schema(format!(
                "{}: content embedded parent received opaque item",
                protocol.as_str()
            ))
        })?;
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
            if !content.variants.values().any(|node| *node == next_node)
                && !content
                    .presence_variants
                    .values()
                    .any(|node| *node == next_node)
            {
                break;
            }
            let child = queue.pop_front().expect("front checked");
            let block =
                self.encode_embedded_item_node(protocol, next_node, child, diagnostics, stats)?;
            blocks.push(raw_from_serialize(&block)?);
        }
        let message = Message {
            role: Role::from_ir_name(&self.message_ir_role_for_variant(protocol, variant_key)),
            content: Vec::new(),
            name: None,
            extensions: Extensions::default(),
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
            (NodeKind::Message, Item::Message(message)) => {
                self.encode_message_node(protocol, message, diagnostics, stats)
            }
            (NodeKind::ToolCall, Item::ToolCall(call)) => {
                self.encode_tool_call_node(protocol, call, diagnostics, stats)
            }
            (NodeKind::ToolResult, Item::ToolResult(result)) => {
                self.encode_tool_result_node(protocol, result, diagnostics, stats)
            }
            (NodeKind::Reasoning, Item::Reasoning(reasoning)) => {
                self.encode_reasoning_node(protocol, reasoning, diagnostics, stats)
            }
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

fn split_stream_path(path: &str) -> Result<Vec<String>, ProtocolIrError> {
    let segments: Vec<String> = path
        .split('.')
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect();
    if segments.is_empty() {
        return Err(ProtocolIrError::Schema(
            "stream event path must not be empty".to_owned(),
        ));
    }
    Ok(segments)
}

fn take_stream_path_opt(
    wire: &mut WireObject,
    path: Option<&str>,
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let segments = split_stream_path(path)?;
    take_stream_path(wire, &segments, stats)
}

fn take_stream_path(
    wire: &mut WireObject,
    path: &[String],
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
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

fn take_stream_path_in_node(
    node: &mut PathNode,
    path: &[String],
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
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
            let index = path[0].parse::<usize>().map_err(|_| {
                ProtocolIrError::Schema(format!("array path segment {} is not an index", path[0]))
            })?;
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
        PathNode::Array(array) => array
            .iter()
            .all(|item| matches!(item.get().trim(), "null" | "{}" | "[]")),
    }
}

fn peek_stream_optional_string(
    protocol: ProtocolId,
    wire: &WireObject,
    path: Option<&str>,
    field: &str,
) -> Result<Option<String>, ProtocolIrError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let Some(raw) = read_path_raw(wire, &split_stream_path(path)?)? else {
        return Ok(None);
    };
    if raw.get().trim() == "null" {
        return Ok(None);
    }
    Ok(Some(parse_string(
        protocol,
        Direction::Decode,
        NodeKind::StreamEvent,
        field,
        &raw,
    )?))
}

fn take_stream_optional_string(
    protocol: ProtocolId,
    wire: &mut WireObject,
    path: Option<&str>,
    field: &str,
    stats: &mut EngineStats,
) -> Result<Option<String>, ProtocolIrError> {
    let Some(raw) = take_stream_path_opt(wire, path, stats)? else {
        return Ok(None);
    };
    if raw.get().trim() == "null" {
        return Ok(None);
    }
    Ok(Some(parse_string(
        protocol,
        Direction::Decode,
        NodeKind::StreamEvent,
        field,
        &raw,
    )?))
}

fn take_stream_index(
    protocol: ProtocolId,
    wire: &mut WireObject,
    path: Option<&str>,
    default: usize,
    field: &str,
    stats: &mut EngineStats,
) -> Result<usize, ProtocolIrError> {
    let Some(raw) = take_stream_path_opt(wire, path, stats)? else {
        return Ok(default);
    };
    if raw.get().trim() == "null" {
        return Ok(default);
    }
    let value = parse_u64(
        protocol,
        Direction::Decode,
        NodeKind::StreamEvent,
        field,
        &raw,
    )?;
    usize::try_from(value).map_err(|_| ProtocolIrError::InvalidFieldValue {
        protocol,
        direction: Direction::Decode,
        node: NodeKind::StreamEvent,
        field: field.to_owned(),
        message: "index does not fit usize".to_owned(),
    })
}

fn put_stream_string(
    wire: &mut WireObject,
    path: Option<&str>,
    value: Option<&str>,
    stats: &mut EngineStats,
) -> Result<(), ProtocolIrError> {
    put_stream_json(wire, path, value, stats)
}

fn put_stream_index(
    wire: &mut WireObject,
    path: Option<&str>,
    value: Option<usize>,
    stats: &mut EngineStats,
) -> Result<(), ProtocolIrError> {
    put_stream_json(wire, path, value.as_ref(), stats)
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
    insert_stream_path(wire, path, raw_from_serialize(value)?, stats)
}

fn insert_stream_path(
    wire: &mut WireObject,
    path: &str,
    value: Box<RawValue>,
    stats: &mut EngineStats,
) -> Result<(), ProtocolIrError> {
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
        StreamEvent::ContentDelta {
            index,
            part_index,
            delta,
        } => {
            drop_if_unmapped(
                "index",
                *index != variant.default_index.unwrap_or(0),
                variant.index.is_some(),
            );
            drop_if_unmapped(
                "part_index",
                *part_index != variant.default_part_index.unwrap_or(0),
                variant.part_index.is_some(),
            );
            drop_if_unmapped("delta", !delta.is_empty(), variant.delta.is_some());
        }
        StreamEvent::ReasoningDelta { index, delta } => {
            drop_if_unmapped(
                "index",
                *index != variant.default_index.unwrap_or(0),
                variant.index.is_some(),
            );
            drop_if_unmapped("delta", !delta.is_empty(), variant.delta.is_some());
        }
        StreamEvent::ToolCallDelta {
            index,
            call_id,
            name,
            arguments_delta,
        } => {
            drop_if_unmapped(
                "index",
                *index != variant.default_index.unwrap_or(0),
                variant.index.is_some(),
            );
            drop_if_unmapped("call_id", call_id.is_some(), variant.call_id.is_some());
            drop_if_unmapped("name", name.is_some(), variant.name.is_some());
            drop_if_unmapped(
                "arguments_delta",
                !arguments_delta.is_empty(),
                variant.arguments_delta.is_some(),
            );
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
            drop_if_unmapped(
                "finish",
                response.finish.is_some(),
                variant.finish.is_some(),
            );
            drop_if_unmapped("usage", response.usage.is_some(), variant.usage.is_some());
        }
        StreamEvent::Error {
            code,
            message,
            error_type,
        } => {
            drop_if_unmapped("code", code.is_some(), variant.code.is_some());
            drop_if_unmapped("message", !message.is_empty(), variant.message.is_some());
            drop_if_unmapped(
                "error_type",
                error_type.is_some(),
                variant.error_type.is_some(),
            );
        }
        StreamEvent::ItemAdded { index, .. } | StreamEvent::ItemDone { index, .. } => {
            drop_if_unmapped(
                "index",
                *index != variant.default_index.unwrap_or(0),
                variant.index.is_some(),
            );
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
    let wire = parse_string(
        protocol,
        Direction::Decode,
        NodeKind::StreamEvent,
        field,
        raw,
    )?;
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

fn merge_stream_extension_field(
    wire: &mut WireObject,
    key: String,
    raw: Box<RawValue>,
    stats: &mut EngineStats,
) -> Result<(), ProtocolIrError> {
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
fn merge_raw_value(
    existing: Box<RawValue>,
    extension: Box<RawValue>,
) -> Result<Box<RawValue>, ProtocolIrError> {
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

fn merge_wire_objects(
    target: &mut WireObject,
    extension: WireObject,
) -> Result<(), ProtocolIrError> {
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

fn take_path(
    wire: &mut WireObject,
    path: &[String],
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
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

fn read_path_raw(
    wire: &WireObject,
    path: &[String],
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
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

fn read_path_in_node(
    node: &PathNode,
    path: &[String],
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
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
            let index = segment.parse::<usize>().map_err(|_| {
                ProtocolIrError::Schema(format!("array path segment {segment} is not an index"))
            })?;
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

fn insert_path_raw(
    wire: &mut WireObject,
    path: &[String],
    value: Box<RawValue>,
) -> Result<(), ProtocolIrError> {
    if path.is_empty() {
        return Err(ProtocolIrError::Schema(
            "cannot insert value at empty path".to_owned(),
        ));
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

fn insert_path_in_node(
    node: &mut PathNode,
    path: &[String],
    value: Box<RawValue>,
) -> Result<(), ProtocolIrError> {
    if path.is_empty() {
        return Err(ProtocolIrError::Schema(
            "cannot insert value at empty nested path".to_owned(),
        ));
    }
    let segment = &path[0];
    if path.len() == 1 {
        match node {
            PathNode::Object(object) => {
                object.insert_raw(segment.clone(), value);
                return Ok(());
            }
            PathNode::Array(array) => {
                let index = segment.parse::<usize>().map_err(|_| {
                    ProtocolIrError::Schema(format!("array path segment {segment} is not an index"))
                })?;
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
            let index = segment.parse::<usize>().map_err(|_| {
                ProtocolIrError::Schema(format!("array path segment {segment} is not an index"))
            })?;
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

fn merge_extension_field(
    wire: &mut WireObject,
    key: String,
    raw: Box<RawValue>,
) -> Result<(), ProtocolIrError> {
    if let Some(existing) = wire.take(&key) {
        let merged = merge_extension_raw(&existing, raw)?;
        wire.insert_raw(key, merged);
    } else {
        wire.insert_raw(key, raw);
    }
    Ok(())
}

fn merge_extension_raw(
    existing: &RawValue,
    extension: Box<RawValue>,
) -> Result<Box<RawValue>, ProtocolIrError> {
    let base = existing.get().trim();
    let ext = extension.get().trim();
    if base.starts_with('{') && ext.starts_with('{') {
        let mut target = WireObject::parse(existing.get().as_bytes())?;
        for (extra_key, extra_raw) in WireObject::parse(extension.get().as_bytes())?
            .into_extensions()
            .into_entries()
        {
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

fn find_content_parent(
    variants: &std::collections::BTreeMap<String, ItemVariantSpec>,
    node: NodeKind,
) -> Option<(&str, &ContentEmbeddedSpec)> {
    variants.iter().find_map(|(key, spec)| {
        spec.content_embedded
            .iter()
            .find(|content| {
                content.variants.values().any(|variant| *variant == node)
                    || content
                        .presence_variants
                        .values()
                        .any(|variant| *variant == node)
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

fn parse_data_uri(value: &str) -> Option<(Option<String>, String)> {
    let rest = value.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let lowered = meta.to_ascii_lowercase();
    let media = lowered.strip_suffix(";base64")?;
    let media_type = if media.is_empty() {
        None
    } else {
        Some(media.to_owned())
    };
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

fn raw_from_serialize<T: serde::Serialize + ?Sized>(
    value: &T,
) -> Result<Box<RawValue>, ProtocolIrError> {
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

fn parse_string(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<String, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "string")
}

fn parse_bool(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<bool, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "bool")
}

fn parse_u32(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<u32, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "u32")
}

fn parse_u64(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<u64, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "u64")
}

fn parse_i64(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<i64, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "i64")
}

fn parse_f64(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<f64, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "number")
}

fn parse_string_vec(
    protocol: ProtocolId,
    direction: Direction,
    node: NodeKind,
    field: &str,
    raw: &RawValue,
) -> Result<Vec<String>, ProtocolIrError> {
    parse_scalar(protocol, direction, node, field, raw, "string array")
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
        ToolChoiceShape::OpenaiChat | ToolChoiceShape::Responses => {
            ToolChoiceMode::from_ir_name(value)
        }
    }
}

fn decode_tool_choice_wire(
    protocol: ProtocolId,
    shape: ToolChoiceShape,
    raw: Box<RawValue>,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    stats: &mut EngineStats,
) -> Result<ToolChoice, ProtocolIrError> {
    let trimmed = raw.get().trim();
    if !trimmed.starts_with('{') {
        let value = parse_string(
            protocol,
            Direction::Decode,
            NodeKind::ToolChoice,
            "tool_choice",
            &raw,
        )?;
        return Ok(ToolChoice {
            mode: tool_choice_mode_from_wire(shape, &value),
            ..ToolChoice::default()
        });
    }
    stats.nested_objects_decoded += 1;
    let mut wire = WireObject::parse(raw.get().as_bytes())?;
    let mut choice = ToolChoice::default();
    match shape {
        ToolChoiceShape::OpenaiChat => {
            let kind = wire
                .take("type")
                .map(|raw| {
                    parse_string(
                        protocol,
                        Direction::Decode,
                        NodeKind::ToolChoice,
                        "type",
                        &raw,
                    )
                })
                .transpose()?;
            match kind.as_deref() {
                Some("function") | Some("tool") | Some("custom") => {
                    choice.mode = ToolChoiceMode::Named;
                    let path = ["function".to_owned(), "name".to_owned()];
                    let name_raw =
                        take_path(&mut wire, &path, stats)?.or_else(|| wire.take("name"));
                    let Some(name_raw) = name_raw else {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction: Direction::Decode,
                            node: NodeKind::ToolChoice,
                            field: "name".to_owned(),
                            message: "named chat tool_choice requires a tool name".to_owned(),
                        });
                    };
                    choice.name = Some(parse_string(
                        protocol,
                        Direction::Decode,
                        NodeKind::ToolChoice,
                        "name",
                        &name_raw,
                    )?);
                }
                Some(value) => choice.mode = tool_choice_mode_from_wire(shape, value),
                None => {
                    if let Some(mode_raw) = wire.take("mode") {
                        let value = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolChoice,
                            "mode",
                            &mode_raw,
                        )?;
                        choice.mode = tool_choice_mode_from_wire(shape, &value);
                    }
                }
            }
        }
        ToolChoiceShape::Responses => {
            let kind = wire
                .take("type")
                .map(|raw| {
                    parse_string(
                        protocol,
                        Direction::Decode,
                        NodeKind::ToolChoice,
                        "type",
                        &raw,
                    )
                })
                .transpose()?;
            match kind.as_deref() {
                Some("function") | Some("tool") | Some("custom") => {
                    choice.mode = ToolChoiceMode::Named;
                    if let Some(name_raw) = wire.take("name") {
                        choice.name = Some(parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolChoice,
                            "name",
                            &name_raw,
                        )?);
                    }
                    if let Some(namespace_raw) = wire.take("namespace") {
                        choice.namespace = Some(parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolChoice,
                            "namespace",
                            &namespace_raw,
                        )?);
                    }
                    if choice.name.is_none() {
                        return Err(ProtocolIrError::InvalidFieldValue {
                            protocol,
                            direction: Direction::Decode,
                            node: NodeKind::ToolChoice,
                            field: "name".to_owned(),
                            message: "named responses tool_choice requires a tool name".to_owned(),
                        });
                    }
                }
                Some(value) => choice.mode = tool_choice_mode_from_wire(shape, value),
                None => {
                    if let Some(mode_raw) = wire.take("mode") {
                        let value = parse_string(
                            protocol,
                            Direction::Decode,
                            NodeKind::ToolChoice,
                            "mode",
                            &mode_raw,
                        )?;
                        choice.mode = tool_choice_mode_from_wire(shape, &value);
                    }
                }
            }
        }
        ToolChoiceShape::Anthropic => {
            let Some(kind_raw) = wire.take("type") else {
                return Err(ProtocolIrError::InvalidFieldValue {
                    protocol,
                    direction: Direction::Decode,
                    node: NodeKind::ToolChoice,
                    field: "type".to_owned(),
                    message: "anthropic tool_choice requires type".to_owned(),
                });
            };
            let kind = parse_string(
                protocol,
                Direction::Decode,
                NodeKind::ToolChoice,
                "type",
                &kind_raw,
            )?;
            choice.mode = tool_choice_mode_from_wire(shape, &kind);
            if choice.mode == ToolChoiceMode::Named {
                let Some(name_raw) = wire.take("name") else {
                    return Err(ProtocolIrError::InvalidFieldValue {
                        protocol,
                        direction: Direction::Decode,
                        node: NodeKind::ToolChoice,
                        field: "name".to_owned(),
                        message: "anthropic tool tool_choice requires a name".to_owned(),
                    });
                };
                choice.name = Some(parse_string(
                    protocol,
                    Direction::Decode,
                    NodeKind::ToolChoice,
                    "name",
                    &name_raw,
                )?);
            }
        }
        ToolChoiceShape::Gemini => {
            let Some(fcc_raw) = wire.take("functionCallingConfig") else {
                if !wire.is_empty() {
                    choice
                        .extensions
                        .insert_raw("toolConfig", raw_from_serialize(&wire)?);
                }
                return Ok(choice);
            };
            stats.nested_objects_decoded += 1;
            let mut fcc = WireObject::parse(fcc_raw.get().as_bytes())?;
            if let Some(mode_raw) = fcc.take("mode") {
                let mode = parse_string(
                    protocol,
                    Direction::Decode,
                    NodeKind::ToolChoice,
                    "mode",
                    &mode_raw,
                )?;
                choice.mode = tool_choice_mode_from_wire(shape, &mode);
            }
            if let Some(names_raw) = fcc.take("allowedFunctionNames") {
                let names: Result<Vec<String>, _> = serde_json::from_str(names_raw.get());
                match names {
                    Ok(names) if names.len() == 1 && choice.mode == ToolChoiceMode::Required => {
                        choice.mode = ToolChoiceMode::Named;
                        choice.name = names.into_iter().next();
                    }
                    _ => {
                        fcc.insert_raw("allowedFunctionNames", names_raw);
                    }
                }
            }
            if !fcc.is_empty() {
                wire.insert_raw("functionCallingConfig", raw_from_serialize(&fcc)?);
            }
            if !wire.is_empty() {
                choice
                    .extensions
                    .insert_raw("toolConfig", raw_from_serialize(&wire)?);
            }
            return Ok(choice);
        }
    }
    for (key, raw) in wire.into_extensions().into_entries() {
        choice.extensions.insert_raw(key, raw);
    }
    let _ = diagnostics;
    Ok(choice)
}

fn encode_tool_choice_mode(shape: ToolChoiceShape, mode: &ToolChoiceMode) -> String {
    match shape {
        ToolChoiceShape::Anthropic => match mode {
            ToolChoiceMode::Auto => "auto".to_owned(),
            ToolChoiceMode::None => "none".to_owned(),
            ToolChoiceMode::Required => "any".to_owned(),
            ToolChoiceMode::Named => "tool".to_owned(),
            ToolChoiceMode::Other(value) => value.clone(),
        },
        ToolChoiceShape::Gemini => match mode {
            ToolChoiceMode::Auto => "AUTO".to_owned(),
            ToolChoiceMode::None => "NONE".to_owned(),
            ToolChoiceMode::Required | ToolChoiceMode::Named => "ANY".to_owned(),
            ToolChoiceMode::Other(value) => value.to_ascii_uppercase(),
        },
        ToolChoiceShape::OpenaiChat | ToolChoiceShape::Responses => match mode {
            ToolChoiceMode::Auto => "auto".to_owned(),
            ToolChoiceMode::None => "none".to_owned(),
            ToolChoiceMode::Required => "required".to_owned(),
            ToolChoiceMode::Named => "required".to_owned(),
            ToolChoiceMode::Other(value) => value.clone(),
        },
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
        return Err(ProtocolIrError::InvalidFieldValue {
            protocol,
            direction: Direction::Encode,
            node: NodeKind::ToolChoice,
            field: "name".to_owned(),
            message: "named tool_choice requires a tool name".to_owned(),
        });
    }
    if named
        && choice
            .namespace
            .as_deref()
            .is_some_and(|namespace| !namespace.is_empty())
        && shape != ToolChoiceShape::Responses
    {
        diagnostics.push(ConversionDiagnostic::new(
            protocol,
            Direction::Encode,
            NodeKind::ToolChoice,
            "namespace",
            DiagnosticKind::DroppedOnEncode,
            "tool_choice namespace is only representable by the Responses protocol",
        ));
    }
    match shape {
        ToolChoiceShape::OpenaiChat | ToolChoiceShape::Responses => {
            if named {
                stats.nested_objects_encoded += 1;
                let mut wire = WireObject::from_entries(choice.extensions.into_entries());
                if shape == ToolChoiceShape::OpenaiChat {
                    let mut function = WireObject::default();
                    function.insert_raw("name", raw_string(choice.name.as_deref().unwrap_or(""))?);
                    wire.insert_raw("function", raw_from_serialize(&function)?);
                    stats.nested_objects_encoded += 1;
                } else {
                    wire.insert_raw("name", raw_string(choice.name.as_deref().unwrap_or(""))?);
                    if let Some(namespace) = choice.namespace.as_deref() {
                        wire.insert_raw("namespace", raw_string(namespace)?);
                    }
                }
                wire.insert_raw("type", raw_string("function")?);
                return raw_from_serialize(&wire);
            }
            if !choice.extensions.is_empty() {
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Encode,
                    NodeKind::ToolChoice,
                    "tool_choice",
                    DiagnosticKind::DroppedOnEncode,
                    "scalar tool_choice mode cannot carry tool_choice extensions",
                ));
            }
            raw_string(&encode_tool_choice_mode(shape, &choice.mode))
        }
        ToolChoiceShape::Anthropic => {
            stats.nested_objects_encoded += 1;
            let mut wire = WireObject::from_entries(choice.extensions.into_entries());
            wire.insert_raw(
                "type",
                raw_string(&encode_tool_choice_mode(shape, &choice.mode))?,
            );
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
                diagnostics.push(ConversionDiagnostic::new(
                    protocol,
                    Direction::Encode,
                    NodeKind::ToolChoice,
                    "tool_choice",
                    DiagnosticKind::DroppedOnEncode,
                    format!(
                        "Gemini toolConfig cannot carry tool_choice extensions: {}",
                        dropped.join(", ")
                    ),
                ));
            }
            let mut fcc = match tool_config.take("functionCallingConfig") {
                Some(raw) if raw.get().trim_start().starts_with('{') => {
                    WireObject::parse(raw.get().as_bytes())?
                }
                _ => WireObject::default(),
            };
            fcc.insert_raw(
                "mode",
                raw_string(&encode_tool_choice_mode(shape, &choice.mode))?,
            );
            if named {
                let names = vec![choice.name.as_deref().unwrap_or("").to_owned()];
                fcc.insert_raw("allowedFunctionNames", raw_from_serialize(&names)?);
            }
            tool_config.insert_raw("functionCallingConfig", raw_from_serialize(&fcc)?);
            raw_from_serialize(&tool_config)
        }
    }
}

fn decode_chat_reasoning_wire(
    protocol: ProtocolId,
    raw: Box<RawValue>,
) -> Result<ReasoningConfig, ProtocolIrError> {
    let effort = parse_string(
        protocol,
        Direction::Decode,
        NodeKind::Request,
        "reasoning_effort",
        &raw,
    )?;
    Ok(ReasoningConfig {
        effort: Some(effort),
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
    if let Some(key) = effort_key {
        if let Some(raw) = object.take(key) {
            stats.wire_fields_consumed += 1;
            let effort = parse_string(
                protocol,
                Direction::Decode,
                NodeKind::ReasoningConfig,
                "effort",
                &raw,
            )?;
            config.effort = Some(if lowercase_effort {
                effort.to_ascii_lowercase()
            } else {
                effort
            });
        }
    }
    if let Some(key) = budget_key {
        if let Some(raw) = object.take(key) {
            stats.wire_fields_consumed += 1;
            config.max_tokens = Some(parse_u32(
                protocol,
                Direction::Decode,
                NodeKind::ReasoningConfig,
                "max_tokens",
                &raw,
            )?);
        }
    }
    if let Some(key) = summary_key {
        if let Some(raw) = object.take(key) {
            stats.wire_fields_consumed += 1;
            config.summary = Some(parse_string(
                protocol,
                Direction::Decode,
                NodeKind::ReasoningConfig,
                "summary",
                &raw,
            )?);
        }
    }
    merge_remaining_extensions(&mut config.extensions, object, stats);
    Ok(config)
}

fn decode_responses_reasoning_wire(
    protocol: ProtocolId,
    raw: &RawValue,
    stats: &mut EngineStats,
) -> Result<ReasoningConfig, ProtocolIrError> {
    decode_reasoning_object(
        protocol,
        raw,
        Some("effort"),
        None,
        Some("summary"),
        false,
        stats,
    )
}

fn decode_anthropic_reasoning_wire(
    protocol: ProtocolId,
    thinking: Option<Box<RawValue>>,
    effort: Option<Box<RawValue>>,
    stats: &mut EngineStats,
) -> Result<ReasoningConfig, ProtocolIrError> {
    let mut config = match thinking {
        Some(raw) => decode_reasoning_object(
            protocol,
            &raw,
            None,
            Some("budget_tokens"),
            None,
            false,
            stats,
        )?,
        None => ReasoningConfig::default(),
    };
    if let Some(raw) = effort {
        config.effort = Some(parse_string(
            protocol,
            Direction::Decode,
            NodeKind::ReasoningConfig,
            "effort",
            &raw,
        )?);
    }
    Ok(config)
}

fn take_gemini_reasoning_wire(
    extensions: &mut Extensions,
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let thinking = extensions.take("thinkingConfig");
    if thinking.is_some() {
        stats.wire_fields_consumed += 1;
    }
    Ok(thinking)
}

fn decode_gemini_reasoning_wire(
    protocol: ProtocolId,
    raw: &RawValue,
    stats: &mut EngineStats,
) -> Result<ReasoningConfig, ProtocolIrError> {
    decode_reasoning_object(
        protocol,
        raw,
        Some("thinkingLevel"),
        Some("thinkingBudget"),
        None,
        true,
        stats,
    )
}

fn encode_responses_reasoning(
    protocol: ProtocolId,
    reasoning: ReasoningConfig,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    wire: &mut WireObject,
    stats: &mut EngineStats,
) -> Result<bool, ProtocolIrError> {
    if reasoning.max_tokens.is_some() {
        push_reasoning_drop(
            protocol,
            diagnostics,
            "Responses reasoning does not support max_tokens",
        );
    }
    let mut object = WireObject::default();
    if let Some(effort) = reasoning.effort {
        object.insert_raw("effort", raw_string(&effort)?);
    }
    if let Some(summary) = reasoning.summary {
        object.insert_raw("summary", raw_string(&summary)?);
    }
    for (key, raw) in reasoning.extensions.into_entries() {
        object.insert_raw(key, raw);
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
    if reasoning.max_tokens.is_some()
        || reasoning.summary.is_some()
        || !reasoning.extensions.is_empty()
    {
        push_reasoning_drop(
            protocol,
            diagnostics,
            "OpenAI Chat reasoning only supports reasoning_effort",
        );
    }
    let Some(effort) = reasoning.effort else {
        return Ok(false);
    };
    wire.insert_raw("reasoning_effort", raw_string(&effort)?);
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
        push_reasoning_drop(
            protocol,
            diagnostics,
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
    let mut thinking = WireObject::default();
    for (key, raw) in extensions.into_entries() {
        thinking.insert_raw(key, raw);
    }
    if let Some(budget) = max_tokens {
        thinking.insert_raw("budget_tokens", raw_from_serialize(&budget)?);
        if thinking.get("type").is_none() {
            thinking.insert_raw("type", raw_string("enabled")?);
        }
    }
    if !thinking.is_empty() {
        stats.nested_objects_encoded += 1;
        wire.insert_raw("thinking", raw_from_serialize(&thinking)?);
        wrote = true;
    }
    if let Some(effort) = effort {
        if let Some(mapped) = map_anthropic_reasoning_effort(&effort) {
            insert_path_raw(
                wire,
                &["output_config".to_owned(), "effort".to_owned()],
                raw_string(mapped)?,
            )?;
            wrote = true;
        } else {
            push_reasoning_drop(
                protocol,
                diagnostics,
                "Anthropic cannot represent reasoning effort value",
            );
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
        push_reasoning_drop(
            protocol,
            diagnostics,
            "Gemini thinkingConfig does not support summary",
        );
    }
    let ReasoningConfig {
        effort,
        max_tokens,
        summary: _,
        extensions,
    } = reasoning;
    let mut thinking = WireObject::default();
    for (key, raw) in extensions.into_entries() {
        thinking.insert_raw(key, raw);
    }
    if let Some(effort) = effort {
        thinking.insert_raw("thinkingLevel", raw_string(&effort.to_ascii_uppercase())?);
    }
    if let Some(budget) = max_tokens {
        thinking.insert_raw("thinkingBudget", raw_from_serialize(&budget)?);
    }
    if thinking.is_empty() {
        return Ok(false);
    }
    stats.nested_objects_encoded += 1;
    insert_path_raw(
        wire,
        &["generationConfig".to_owned(), "thinkingConfig".to_owned()],
        raw_from_serialize(&thinking)?,
    )?;
    Ok(true)
}

fn push_reasoning_drop(
    protocol: ProtocolId,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    reason: &str,
) {
    diagnostics.push(ConversionDiagnostic::new(
        protocol,
        Direction::Encode,
        NodeKind::Request,
        "reasoning",
        DiagnosticKind::DroppedOnEncode,
        reason,
    ));
}

fn decode_response_format_wire(
    protocol: ProtocolId,
    shape: ResponseFormatShape,
    raw: Box<RawValue>,
    stats: &mut EngineStats,
) -> Result<ResponseFormat, ProtocolIrError> {
    match shape {
        ResponseFormatShape::Gemini => decode_gemini_response_format(protocol, raw, stats),
        ResponseFormatShape::OpenaiChat | ResponseFormatShape::Responses => {
            decode_openai_response_format(protocol, shape, raw, stats)
        }
    }
}

fn take_optional_typed_field<T: DeserializeOwned>(wire: &mut WireObject, key: &str) -> Option<T> {
    let value = wire
        .get(key)
        .and_then(|raw| serde_json::from_str::<T>(raw.get()).ok())?;
    wire.take(key)?;
    Some(value)
}

fn decode_openai_response_format(
    _protocol: ProtocolId,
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
    let kind = wire
        .take("type")
        .and_then(|raw| serde_json::from_str::<String>(raw.get()).ok());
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

fn decode_gemini_response_format(
    _protocol: ProtocolId,
    raw: Box<RawValue>,
    stats: &mut EngineStats,
) -> Result<ResponseFormat, ProtocolIrError> {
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
        (_, schema) => match schema {
            Some(schema) => {
                let mut wire = WireObject::default();
                if let Some(mime) = mime {
                    wire.insert_raw("responseMimeType", raw_string(&mime)?);
                }
                wire.insert_raw("responseSchema", schema);
                Ok(ResponseFormat::Other(raw_from_serialize(&wire)?))
            }
            None => Ok(ResponseFormat::Other(raw)),
        },
    }
}

fn gemini_schema_title(schema: &RawValue) -> Option<String> {
    let trimmed = schema.get().trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let object = WireObject::parse(trimmed.as_bytes()).ok()?;
    let raw = object.get("title")?;
    serde_json::from_str::<String>(raw.get()).ok()
}

fn take_gemini_response_format_wire(
    extensions: &mut Extensions,
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
    let mime = extensions.take("responseMimeType");
    let schema = extensions.take("responseSchema");
    if mime.is_none() && schema.is_none() {
        return Ok(None);
    }
    let mut wire = WireObject::default();
    if let Some(mime) = mime {
        stats.wire_fields_consumed += 1;
        wire.insert_raw("responseMimeType", mime);
    }
    if let Some(schema) = schema {
        stats.wire_fields_consumed += 1;
        wire.insert_raw("responseSchema", schema);
    }
    Ok(Some(raw_from_serialize(&wire)?))
}

fn push_response_format_drop(
    protocol: ProtocolId,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    reason: &str,
) {
    diagnostics.push(ConversionDiagnostic::new(
        protocol,
        Direction::Encode,
        NodeKind::Request,
        "response_format",
        DiagnosticKind::DroppedOnEncode,
        reason,
    ));
}

fn encode_openai_response_format(
    protocol: ProtocolId,
    shape: ResponseFormatShape,
    format: ResponseFormat,
    diagnostics: &mut Vec<ConversionDiagnostic>,
    stats: &mut EngineStats,
) -> Result<Option<Box<RawValue>>, ProtocolIrError> {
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
            let mut outer = WireObject::from_entries(extensions.into_entries());
            let mut format_wire = if shape == ResponseFormatShape::OpenaiChat {
                stats.nested_objects_encoded += 1;
                let mut inner = WireObject::from_entries(schema_extensions.into_entries());
                if let Some(name) = name {
                    inner.insert_raw("name", raw_string(&name)?);
                }
                if let Some(description) = description {
                    inner.insert_raw("description", raw_string(&description)?);
                }
                inner.insert_raw("schema", schema);
                if let Some(strict) = strict {
                    inner.insert_raw("strict", raw_from_serialize(&strict)?);
                }
                let nested = raw_from_serialize(&inner)?;
                outer.insert_raw("json_schema", nested);
                outer
            } else {
                let mut flat = outer;
                for (key, raw) in schema_extensions.into_entries() {
                    flat.insert_raw(key, raw);
                }
                if let Some(name) = name {
                    flat.insert_raw("name", raw_string(&name)?);
                }
                if let Some(description) = description {
                    flat.insert_raw("description", raw_string(&description)?);
                }
                flat.insert_raw("schema", schema);
                if let Some(strict) = strict {
                    flat.insert_raw("strict", raw_from_serialize(&strict)?);
                }
                flat
            };
            format_wire.insert_raw("type", raw_string("json_schema")?);
            Ok(Some(raw_from_serialize(&format_wire)?))
        }
        ResponseFormat::Other(raw) => {
            let trimmed = raw.get().trim();
            let valid_object = trimmed.starts_with('{')
                && WireObject::parse(trimmed.as_bytes())
                    .ok()
                    .is_some_and(|object| {
                        object
                            .get("type")
                            .and_then(|value| serde_json::from_str::<String>(value.get()).ok())
                            .is_some()
                    });
            if valid_object {
                Ok(Some(raw))
            } else {
                push_response_format_drop(
                    protocol,
                    diagnostics,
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
    match format {
        ResponseFormat::Text { extensions } => {
            if !extensions.is_empty() {
                push_response_format_drop(
                    protocol,
                    diagnostics,
                    "Gemini cannot represent response_format extensions on scalar text format",
                );
            }
            insert_path_raw(
                wire,
                &["generationConfig".to_owned(), "responseMimeType".to_owned()],
                raw_string("text/plain")?,
            )?;
            Ok(true)
        }
        ResponseFormat::JsonObject { extensions } => {
            if !extensions.is_empty() {
                push_response_format_drop(
                    protocol,
                    diagnostics,
                    "Gemini cannot represent response_format extensions on json_object format",
                );
            }
            insert_path_raw(
                wire,
                &["generationConfig".to_owned(), "responseMimeType".to_owned()],
                raw_string("application/json")?,
            )?;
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
            if name.is_some()
                || description.is_some()
                || strict.is_some()
                || !extensions.is_empty()
                || !schema_extensions.is_empty()
            {
                push_response_format_drop(
                    protocol,
                    diagnostics,
                    "Gemini responseSchema cannot represent response_format name/description/strict/extensions; schema payload is preserved",
                );
            }
            insert_path_raw(
                wire,
                &["generationConfig".to_owned(), "responseMimeType".to_owned()],
                raw_string("application/json")?,
            )?;
            insert_path_raw(
                wire,
                &["generationConfig".to_owned(), "responseSchema".to_owned()],
                schema,
            )?;
            Ok(true)
        }
        ResponseFormat::Other(raw) => {
            let trimmed = raw.get().trim();
            if trimmed.starts_with('{') {
                let mut object = WireObject::parse(trimmed.as_bytes())?;
                let mime = object.take("responseMimeType");
                let schema = object.take("responseSchema");
                if mime.is_none() && schema.is_none() {
                    push_response_format_drop(
                        protocol,
                        diagnostics,
                        "Gemini cannot represent opaque response_format payload",
                    );
                    return Ok(false);
                }
                if !object.is_empty() {
                    push_response_format_drop(
                        protocol,
                        diagnostics,
                        "Gemini response_format opaque payload has unsupported fields",
                    );
                }
                if let Some(mime) = mime {
                    insert_path_raw(
                        wire,
                        &["generationConfig".to_owned(), "responseMimeType".to_owned()],
                        mime,
                    )?;
                }
                if let Some(schema) = schema {
                    insert_path_raw(
                        wire,
                        &["generationConfig".to_owned(), "responseSchema".to_owned()],
                        schema,
                    )?;
                }
                Ok(true)
            } else if trimmed.starts_with('"') {
                insert_path_raw(
                    wire,
                    &["generationConfig".to_owned(), "responseMimeType".to_owned()],
                    raw,
                )?;
                Ok(true)
            } else {
                push_response_format_drop(
                    protocol,
                    diagnostics,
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
            let Some(raw) =
                encode_openai_response_format(protocol, shape, format, diagnostics, stats)?
            else {
                return Ok(false);
            };
            wire.insert_raw("response_format", raw);
            Ok(true)
        }
        ResponseFormatShape::Responses => {
            let Some(raw) =
                encode_openai_response_format(protocol, shape, format, diagnostics, stats)?
            else {
                return Ok(false);
            };
            insert_path_raw(wire, &["text".to_owned(), "format".to_owned()], raw)?;
            Ok(true)
        }
        ResponseFormatShape::Gemini => {
            encode_gemini_response_format(protocol, format, wire, diagnostics)
        }
    }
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
