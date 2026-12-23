//! Complete Responses Direct tool-envelope projection. No routing or error policy.
use crate::tool_markup::V3DirectResponseHookFailure;
use routecodex_v3_config::table_fsm;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use super::harvest::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CarrierKindUpdate {
    PartAdded,
    Delta,
    TextDone,
    PartDone,
    ItemDone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeliveredEventUpdate {
    ItemAdded,
    ItemDone,
    PartAdded,
    TextDelta,
    TextDone,
    PartDone,
}

#[derive(Clone, Copy)]
struct ResponsesEventRule {
    event_type: &'static str,
    carrier: bool,
    snapshot: bool,
    early_snapshot: bool,
    terminal: bool,
    message_association: bool,
    carrier_kind: Option<CarrierKindUpdate>,
    delivered: Option<DeliveredEventUpdate>,
}

fn apply_carrier_kind_update(update: CarrierKindUpdate, kinds: &mut CarrierKinds) {
    match update {
        CarrierKindUpdate::PartAdded => kinds.part_added = true,
        CarrierKindUpdate::Delta => kinds.delta = true,
        CarrierKindUpdate::TextDone => kinds.text_done = true,
        CarrierKindUpdate::PartDone => kinds.part_done = true,
        CarrierKindUpdate::ItemDone => kinds.item_done = true,
    }
}

fn apply_delivered_event_update(
    update: DeliveredEventUpdate,
    slot: &mut DeliveredItem,
    content_index: usize,
    event: &Value,
) {
    match update {
        DeliveredEventUpdate::ItemAdded => slot.added = true,
        DeliveredEventUpdate::ItemDone => slot.done = true,
        DeliveredEventUpdate::PartAdded => {
            slot.parts.entry(content_index).or_default().added = true;
        }
        DeliveredEventUpdate::TextDelta => {
            if let Some(delta) = event["delta"].as_str() {
                slot.parts
                    .entry(content_index)
                    .or_default()
                    .text
                    .push_str(delta);
            }
        }
        DeliveredEventUpdate::TextDone => {
            let part = slot.parts.entry(content_index).or_default();
            if let Some(text) = event["text"].as_str() {
                part.text = text.to_owned();
            }
            part.text_done = true;
        }
        DeliveredEventUpdate::PartDone => {
            slot.parts.entry(content_index).or_default().part_done = true;
        }
    }
}

// @table:decisions object=ResponsesToolMarkupEvent module=protocol-tool-markup
const RESPONSES_EVENT_RULES: &[ResponsesEventRule] = &[
    ResponsesEventRule {
        event_type: "response.output_item.added",
        carrier: true,
        snapshot: false,
        early_snapshot: false,
        terminal: false,
        message_association: false,
        carrier_kind: None,
        delivered: Some(DeliveredEventUpdate::ItemAdded),
    },
    ResponsesEventRule {
        event_type: "response.output_item.done",
        carrier: true,
        snapshot: false,
        early_snapshot: false,
        terminal: false,
        message_association: false,
        carrier_kind: Some(CarrierKindUpdate::ItemDone),
        delivered: Some(DeliveredEventUpdate::ItemDone),
    },
    ResponsesEventRule {
        event_type: "response.content_part.added",
        carrier: true,
        snapshot: false,
        early_snapshot: false,
        terminal: false,
        message_association: true,
        carrier_kind: Some(CarrierKindUpdate::PartAdded),
        delivered: Some(DeliveredEventUpdate::PartAdded),
    },
    ResponsesEventRule {
        event_type: "response.content_part.done",
        carrier: true,
        snapshot: false,
        early_snapshot: false,
        terminal: false,
        message_association: true,
        carrier_kind: Some(CarrierKindUpdate::PartDone),
        delivered: Some(DeliveredEventUpdate::PartDone),
    },
    ResponsesEventRule {
        event_type: "response.output_text.delta",
        carrier: true,
        snapshot: false,
        early_snapshot: false,
        terminal: false,
        message_association: true,
        carrier_kind: Some(CarrierKindUpdate::Delta),
        delivered: Some(DeliveredEventUpdate::TextDelta),
    },
    ResponsesEventRule {
        event_type: "response.output_text.done",
        carrier: true,
        snapshot: false,
        early_snapshot: false,
        terminal: false,
        message_association: true,
        carrier_kind: Some(CarrierKindUpdate::TextDone),
        delivered: Some(DeliveredEventUpdate::TextDone),
    },
    ResponsesEventRule {
        event_type: "response.created",
        carrier: false,
        snapshot: true,
        early_snapshot: true,
        terminal: false,
        message_association: false,
        carrier_kind: None,
        delivered: None,
    },
    ResponsesEventRule {
        event_type: "response.in_progress",
        carrier: false,
        snapshot: true,
        early_snapshot: true,
        terminal: false,
        message_association: false,
        carrier_kind: None,
        delivered: None,
    },
    ResponsesEventRule {
        event_type: "response.queued",
        carrier: false,
        snapshot: true,
        early_snapshot: true,
        terminal: false,
        message_association: false,
        carrier_kind: None,
        delivered: None,
    },
    ResponsesEventRule {
        event_type: "response.completed",
        carrier: false,
        snapshot: true,
        early_snapshot: false,
        terminal: true,
        message_association: false,
        carrier_kind: None,
        delivered: None,
    },
    ResponsesEventRule {
        event_type: "response.incomplete",
        carrier: false,
        snapshot: true,
        early_snapshot: false,
        terminal: true,
        message_association: false,
        carrier_kind: None,
        delivered: None,
    },
];

// @table:decisions object=ResponsesMessageItemType module=tool-markup
const RESPONSES_MESSAGE_ITEM_TYPES: &[(&str, &str)] = &[("message", "message")];
// @table:decisions object=ResponsesFunctionCallItemType module=tool-markup
const RESPONSES_FUNCTION_CALL_ITEM_TYPES: &[(&str, &str)] = &[("function_call", "function_call")];
// @table:decisions object=ResponsesTextPartType module=tool-markup
const RESPONSES_TEXT_PART_TYPES: &[(&str, &str)] = &[("output_text", "output_text")];

fn responses_event_rule(event_type: Option<&str>) -> Option<&'static ResponsesEventRule> {
    table_fsm::select(RESPONSES_EVENT_RULES, |rule| {
        Some(rule.event_type) == event_type
    })
}

fn is_carrier_event(event_type: Option<&str>) -> bool {
    responses_event_rule(event_type).is_some_and(|rule| rule.carrier)
}

fn is_snapshot_event(event_type: Option<&str>) -> bool {
    responses_event_rule(event_type).is_some_and(|rule| rule.snapshot)
}

fn is_early_snapshot_event(event_type: Option<&str>) -> bool {
    responses_event_rule(event_type).is_some_and(|rule| rule.early_snapshot)
}

fn is_terminal_event(event_type: Option<&str>) -> bool {
    responses_event_rule(event_type).is_some_and(|rule| rule.terminal)
}

pub fn event_has_unrepresentable_extension(event: &Value) -> bool {
    event.as_object().is_some_and(|object| {
        object.keys().any(|key| {
            table_fsm::select(KNOWN_EVENT_FIELDS, |(field, _)| *field == key.as_str()).is_none()
        })
    }) || !empty_logprobs(event)
        || event
            .get("item")
            .is_some_and(|item| !known_message_item(item))
        || event.get("part").is_some_and(|part| !known_text_part(part))
}

fn unique_terminal_indexes(
    items: &[Value],
    key: impl Fn(&Value) -> Option<String>,
) -> HashMap<String, Option<usize>> {
    let mut indexes = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        let Some(key) = key(item) else {
            continue;
        };
        indexes
            .entry(key)
            .and_modify(|slot: &mut Option<usize>| *slot = None)
            .or_insert(Some(index));
    }
    indexes
}

struct TerminalAssociation {
    types: Vec<Option<String>>,
    by_id: HashMap<String, Option<usize>>,
    by_call_id: HashMap<String, Option<usize>>,
    by_wire_index: HashMap<usize, Option<usize>>,
}

fn bind_association<K: Eq + std::hash::Hash>(
    bindings: &mut HashMap<K, Option<usize>>,
    key: K,
    index: usize,
) {
    bindings
        .entry(key)
        .and_modify(|slot| {
            if *slot != Some(index) {
                *slot = None;
            }
        })
        .or_insert(Some(index));
}

impl TerminalAssociation {
    fn new(items: &[Value]) -> Self {
        Self {
            types: items
                .iter()
                .map(|item| item["type"].as_str().map(str::to_owned))
                .collect(),
            by_id: unique_terminal_indexes(items, |item| item["id"].as_str().map(str::to_owned)),
            by_call_id: unique_terminal_indexes(items, |item| {
                item["call_id"].as_str().map(str::to_owned)
            }),
            by_wire_index: HashMap::new(),
        }
    }

    fn bind_events<'a>(&mut self, events: impl Iterator<Item = &'a Value>) {
        let events: Vec<_> = events.collect();
        // A native item may have a new terminal ID while its call ID remains
        // stable. Bind its wire ID once for subsequent argument-only events.
        for event in &events {
            if let Some(item) = event.get("item") {
                if let (Some(index), Some(id)) = (self.item_index(item), item["id"].as_str()) {
                    bind_association(&mut self.by_id, id.to_owned(), index);
                }
            }
        }
        for event in events {
            let index = if let Some(item) = event.get("item") {
                self.item_index(item)
            } else {
                self.lookup(event["item_id"].as_str(), event["call_id"].as_str(), None)
            };
            if let (Some(index), Some(wire)) = (index, event["output_index"].as_u64()) {
                bind_association(&mut self.by_wire_index, wire as usize, index);
            }
        }
    }

    fn lookup(
        &self,
        id: Option<&str>,
        call_id: Option<&str>,
        item_type: Option<&str>,
    ) -> Option<usize> {
        let by_id = id.and_then(|id| self.by_id.get(id).copied().flatten());
        let by_call = call_id.and_then(|id| self.by_call_id.get(id).copied().flatten());
        if matches!((by_id, by_call), (Some(left), Some(right)) if left != right) {
            return None;
        }
        by_id.or(by_call).filter(|index| {
            item_type.is_none_or(|item_type| {
                self.types
                    .get(*index)
                    .and_then(Option::as_deref)
                    .is_none_or(|terminal_type| terminal_type == item_type)
            })
        })
    }

    fn item_index(&self, item: &Value) -> Option<usize> {
        self.lookup(
            item["id"].as_str(),
            item["call_id"].as_str(),
            item["type"].as_str(),
        )
    }

    fn event_index(&self, event: &Value) -> Option<usize> {
        let identity = if let Some(item) = event.get("item") {
            self.item_index(item)
        } else {
            self.lookup(event["item_id"].as_str(), event["call_id"].as_str(), None)
        };
        identity.or_else(|| {
            event["output_index"]
                .as_u64()
                .and_then(|wire| self.by_wire_index.get(&(wire as usize)).copied().flatten())
        })
    }
}

fn event_requires_message_association(event: &Value) -> bool {
    let item = event.get("item");
    let part = event.get("part");
    let facts = super::message_association_chip::MessageAssociationFacts {
        has_item: item.is_some(),
        item_is_message: item.is_some_and(|item| {
            routecodex_v3_config::table_fsm::contains_key_opt(
                RESPONSES_MESSAGE_ITEM_TYPES,
                item["type"].as_str(),
            )
        }),
        has_part: part.is_some(),
        part_is_output_text: part.is_some_and(|part| {
            routecodex_v3_config::table_fsm::contains_key_opt(
                RESPONSES_TEXT_PART_TYPES,
                part["type"].as_str(),
            )
        }),
        rule_association: responses_event_rule(event["type"].as_str())
            .is_some_and(|rule| rule.message_association),
    };
    super::message_association_chip::requires_message_association(facts)
}

fn projected_terminal_index(index: usize, plans: &[Replacement]) -> usize {
    plans.iter().find(|plan| plan.old == index).map_or_else(
        || {
            let shift: isize = plans
                .iter()
                .filter(|plan| plan.old < index)
                .map(|plan| plan.items.len() as isize - 1)
                .sum();
            (index as isize + shift).max(0) as usize
        },
        |plan| plan.start,
    )
}

fn rewrite_snapshot(
    snapshot: &mut Vec<Value>,
    plans: &[Replacement],
    association: &TerminalAssociation,
) -> bool {
    let original = std::mem::take(snapshot);
    let mut unknown = Vec::new();
    let mut associated = Vec::new();
    for item in original {
        if let Some(index) = association.item_index(&item) {
            associated.push((index, item));
        } else if routecodex_v3_config::table_fsm::contains_key_opt(
            RESPONSES_MESSAGE_ITEM_TYPES,
            item["type"].as_str(),
        ) {
            return false;
        } else {
            if !associated.is_empty() {
                return false;
            }
            unknown.push(item);
        }
    }
    associated.sort_by_key(|(index, _)| *index);
    let mut next = unknown;
    for (index, item) in associated {
        if let Some(plan) = plans.iter().find(|plan| plan.old == index) {
            next.extend(plan.items.clone());
        } else {
            next.push(item);
        }
    }
    *snapshot = next;
    true
}

type V3DirectDsmlRewriteResult = Result<Option<(Vec<Vec<u8>>, usize)>, V3DirectResponseHookFailure>;

pub fn rewrite_v3_direct_dsml_attempt(
    frames: &[impl AsRef<[u8]>],
    flushed: usize,
    context: &V3DirectDsmlContext,
) -> V3DirectDsmlRewriteResult {
    use routecodex_v3_sse::{
        build_v3_sse_transport_in_01_raw_chunk, SseField, SseIncrementalDecoder, SseTransportLimits,
    };
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let mut events = Vec::new();
    for bytes in frames {
        let Ok(decoded) = decoder.push(build_v3_sse_transport_in_01_raw_chunk(bytes.as_ref()))
        else {
            return Ok(None);
        };
        for frame in decoded {
            let data = frame
                .frame()
                .fields()
                .iter()
                .filter_map(|f| match f {
                    SseField::Named { name, value } if name == "data" => Some(value.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let value = serde_json::from_str::<Value>(&data).ok();
            events.push((frame, value));
        }
    }
    if decoder.finish().is_err() {
        return Ok(None);
    }
    let Some(terminal) = events.iter().position(|(_, v)| {
        v.as_ref()
            .is_some_and(|v| is_terminal_event(v["type"].as_str()))
    }) else {
        if events
            .iter()
            .any(|(_, v)| v.as_ref().is_some_and(|v| v.get("choices").is_some()))
        {
            return rewrite_chat_direct_sse_attempt(frames, &events, context);
        }
        return Ok(None);
    };
    let Some(terminal_response) = events[terminal].1.as_ref().map(|event| &event["response"])
    else {
        return Ok(None);
    };
    let terminal_items = terminal_response["output"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut association = TerminalAssociation::new(&terminal_items);
    association.bind_events(events.iter().filter_map(|(_, value)| value.as_ref()));
    let mut protected: HashSet<usize> = HashSet::new();
    let mut unbound_wire_indexes = Vec::new();
    for (_, value) in events.iter() {
        let Some(event) = value.as_ref() else {
            continue;
        };
        let carrier = is_carrier_event(event["type"].as_str());
        if carrier && event_has_unrepresentable_extension(event) {
            if let Some(index) = association.event_index(event) {
                protected.insert(index);
            } else if event_requires_message_association(event) {
                return Ok(None);
            } else if let Some(index) = event["output_index"].as_u64() {
                unbound_wire_indexes.push(index as usize);
            }
        }
        let snapshot = is_snapshot_event(event["type"].as_str());
        if carrier || snapshot {
            continue;
        }
        // An unrecognized event with an item association cannot be regenerated
        // or safely re-indexed by this owner. Its affected item keeps provider
        // text so the association remains faithful.
        let index = association.event_index(event);
        if let Some(index) = index {
            protected.insert(index);
        } else if let Some(index) = event["output_index"].as_u64() {
            unbound_wire_indexes.push(index as usize);
        }
    }
    let mut response = terminal_response.clone();
    let plans = normalize_with_protected(&mut response, context, &protected)?;
    if plans.is_empty() {
        return Ok(None);
    }
    // An unbound earlier carrier keeps its original wire slot. A rewrite
    // before it could change that association, so retain the original attempt
    // when the affected ordering cannot be established from identities.
    if !unbound_wire_indexes.is_empty() {
        let first_changed_wire = association
            .by_wire_index
            .iter()
            .filter_map(|(wire, index)| {
                index
                    .filter(|index| plans.iter().any(|plan| plan.old == *index))
                    .map(|_| *wire)
            })
            .min();
        if first_changed_wire
            .is_none_or(|first| unbound_wire_indexes.iter().any(|index| *index >= first))
        {
            return Ok(None);
        }
    }
    // A committed client channel is append-only, so every frame that already
    // crossed it must leave this rewrite byte-identical. The commit probe holds
    // the tail from the first governed marker on, which means a flushed prefix
    // can only carry the leading carrier frames of the item this rewrite
    // harvests. Emit the rest of that item from the delivered carrier state and
    // append the synthesized items after it, keeping the client's frame
    // coordinates and text intact.
    if flushed > 0 && events.len() != frames.len() {
        return Err(V3DirectResponseHookFailure::UnharvestableToolMarkup);
    }
    let flushed = flushed.min(events.len());
    let delivered = delivered_carrier_state(&events, flushed, &association, &plans);
    let kinds = original_carrier_kinds(&events, &association, &plans);
    let mut output = Vec::new();
    let mut emitted = vec![false; plans.len()];
    let mut sequence = flushed as u64;
    let mut terminal_index = 0;
    for (position, (frame, value)) in events.into_iter().enumerate() {
        if position < flushed {
            output.push(frames[position].as_ref().to_vec());
            continue;
        }
        let Some(mut event) = value.filter(|v| {
            v.get("type")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        }) else {
            output.push(
                routecodex_v3_sse::build_v3_sse_transport_out_04_from_v3_sse_transport_in_03(
                    &frame,
                )
                .into_bytes(),
            );
            continue;
        };
        let index = association.event_index(&event);
        if let Some((pi, plan)) = plans
            .iter()
            .enumerate()
            .find(|(_, plan)| Some(plan.old) == index)
        {
            // Known item/content events are replaced together. Unknown extension events survive.
            if is_carrier_event(event["type"].as_str()) {
                let transport = frame.frame().fields().iter().filter(|f| !matches!(f, SseField::Named{name,..} if name == "event" || name == "data")).cloned().collect::<Vec<_>>();
                if !transport.is_empty() {
                    let Some(encoded) = encode_fields(transport) else {
                        return Ok(None);
                    };
                    output.push(encoded);
                }
                if !emitted[pi] {
                    if !resume_emitted_items(
                        &mut output,
                        &mut sequence,
                        plan,
                        delivered.get(&plan.old),
                        kinds.get(&plan.old),
                    ) {
                        return Err(V3DirectResponseHookFailure::UnharvestableToolMarkup);
                    }
                    emitted[pi] = true;
                }
                continue;
            }
        }
        if let Some(index) = index {
            if let Some(slot) = event.get_mut("output_index") {
                *slot = projected_terminal_index(index, &plans).into();
            }
        }
        if position == terminal {
            for (pi, plan) in plans.iter().enumerate() {
                if !emitted[pi]
                    && !resume_emitted_items(
                        &mut output,
                        &mut sequence,
                        plan,
                        delivered.get(&plan.old),
                        kinds.get(&plan.old),
                    )
                {
                    return Err(V3DirectResponseHookFailure::UnharvestableToolMarkup);
                }
            }
            event["response"] = response.clone();
            terminal_index = output.len();
        } else if is_early_snapshot_event(event["type"].as_str()) {
            if let Some(snapshot_response) = event.get_mut("response") {
                if let Some(snapshot) = snapshot_response
                    .get_mut("output")
                    .and_then(Value::as_array_mut)
                {
                    let old_text = joined_text(snapshot);
                    let mut next = snapshot.clone();
                    if !rewrite_snapshot(&mut next, &plans, &association) {
                        return Ok(None);
                    }
                    *snapshot = next;
                    refresh_matching_aggregate(snapshot_response, &old_text);
                }
            }
        }
        event["sequence_number"] = sequence.into();
        sequence += 1;
        let Some(rendered) = render_original_event(&frame, &event, &plans, &association) else {
            return Ok(None);
        };
        output.push(rendered);
    }
    Ok(Some((output, terminal_index)))
}

/// Preserve untouched JSON values as raw text, including numbers outside f64
/// precision and duplicate opaque fields. Only declared protocol fields change.
pub struct RawObject(Vec<(String, Box<serde_json::value::RawValue>)>);

impl<'de> serde::Deserialize<'de> for RawObject {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;
        impl<'de> serde::de::Visitor<'de> for ObjectVisitor {
            type Value = RawObject;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<RawObject, A::Error> {
                let mut fields = Vec::new();
                while let Some(field) = map.next_entry()? {
                    fields.push(field);
                }
                Ok(RawObject(fields))
            }
        }
        deserializer.deserialize_map(ObjectVisitor)
    }
}

impl RawObject {
    pub fn get(&self, name: &str) -> Option<&serde_json::value::RawValue> {
        let mut matches = self.0.iter().filter(|(key, _)| key == name);
        let (_, value) = matches.next()?;
        matches.next().is_none().then_some(value.as_ref())
    }
    pub fn set(&mut self, name: &str, json: String) -> Option<()> {
        let value = serde_json::value::RawValue::from_string(json).ok()?;
        let mut slots = self.0.iter_mut().filter(|(key, _)| key == name);
        if let Some((_, slot)) = slots.next() {
            if slots.next().is_some() {
                return None;
            }
            *slot = value;
        } else {
            self.0.push((name.to_owned(), value));
        }
        Some(())
    }
    pub fn render(&self) -> String {
        format!(
            "{{{}}}",
            self.0
                .iter()
                .map(|(key, value)| format!("{}:{}", Value::String(key.clone()), value.get()))
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

fn planned_output_item(item: &Value, plans: &[Replacement]) -> bool {
    plans
        .iter()
        .flat_map(|plan| plan.items.iter())
        .any(|planned| planned == item)
}

fn render_rewritten_output(
    original_items: &[Value],
    original_raw: &[Box<serde_json::value::RawValue>],
    rewritten: &[Value],
    plans: &[Replacement],
    association: &TerminalAssociation,
) -> Option<String> {
    if original_raw.len() != original_items.len() {
        return None;
    }
    let mut output = Vec::new();
    for item in rewritten {
        if planned_output_item(item, plans) {
            output.push(item.to_string());
            continue;
        }
        let mut candidates = Vec::new();
        if let Some(index) = association.item_index(item) {
            candidates.extend(
                original_items
                    .iter()
                    .enumerate()
                    .filter(|(_, original)| association.item_index(original) == Some(index))
                    .map(|(index, _)| index),
            );
        }
        if candidates.is_empty() {
            if let Some(id) = item["id"].as_str() {
                candidates.extend(
                    original_items
                        .iter()
                        .enumerate()
                        .filter(|(_, original)| original["id"].as_str() == Some(id))
                        .map(|(index, _)| index),
                );
            }
        }
        if candidates.is_empty() {
            if let Some(call_id) = item["call_id"].as_str() {
                candidates.extend(
                    original_items
                        .iter()
                        .enumerate()
                        .filter(|(_, original)| original["call_id"].as_str() == Some(call_id))
                        .map(|(index, _)| index),
                );
            }
        }
        candidates.dedup();
        if let [index] = candidates.as_slice() {
            output.push(original_raw[*index].get().to_owned());
        } else {
            return None;
        }
    }
    Some(format!("[{}]", output.join(",")))
}

fn render_original_event(
    frame: &routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
    event: &Value,
    plans: &[Replacement],
    association: &TerminalAssociation,
) -> Option<Vec<u8>> {
    use routecodex_v3_sse::*;
    let data = frame
        .frame()
        .fields()
        .iter()
        .filter_map(|f| match f {
            SseField::Named { name, value } if name == "data" => Some(value.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let original: Value = serde_json::from_str(&data).ok()?;
    let mut raw: RawObject = serde_json::from_str(&data).ok()?;
    for key in ["output_index", "sequence_number"] {
        if event.get(key) != original.get(key) {
            raw.set(key, event.get(key)?.to_string())?;
        }
    }
    if event.get("response") != original.get("response") {
        let mut response: RawObject = serde_json::from_str(raw.get("response")?.get()).ok()?;
        let original_response: Value = serde_json::from_str(raw.get("response")?.get()).ok()?;
        let original_items = original_response["output"].as_array()?;
        let original_raw: Vec<Box<serde_json::value::RawValue>> =
            serde_json::from_str(response.get("output")?.get()).ok()?;
        let rewritten = event["response"]["output"].as_array()?;
        let output =
            render_rewritten_output(original_items, &original_raw, rewritten, plans, association)?;
        response.set("output", output)?;
        if event["response"].get("output_text") != original["response"].get("output_text") {
            response.set("output_text", event["response"]["output_text"].to_string())?;
        }
        if event["response"].get("finish_reason") != original["response"].get("finish_reason") {
            response.set(
                "finish_reason",
                event["response"]["finish_reason"].to_string(),
            )?;
        }
        raw.set("response", response.render())?;
    }
    if event.get("finish_reason") != original.get("finish_reason") {
        raw.set("finish_reason", event.get("finish_reason")?.to_string())?;
    }
    if event.get("choices") != original.get("choices") && original.get("choices").is_some() {
        let mut choices: Vec<RawObject> = serde_json::from_str(raw.get("choices")?.get()).ok()?;
        if let Some(first) = choices.first_mut() {
            first.set(
                "finish_reason",
                event.pointer("/choices/0/finish_reason")?.to_string(),
            )?;
        }
        raw.set(
            "choices",
            format!(
                "[{}]",
                choices
                    .iter()
                    .map(RawObject::render)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        )?;
    }
    let mut inserted = false;
    let mut fields = Vec::new();
    for field in frame.frame().fields() {
        if matches!(field, SseField::Named{name,..} if name == "data") {
            if !inserted {
                fields.push(SseField::Named {
                    name: "data".into(),
                    value: raw.render(),
                });
                inserted = true;
            }
        } else {
            fields.push(field.clone());
        }
    }
    encode_fields(fields)
}

fn rewrite_chat_direct_sse_attempt<T>(
    frames: &[impl AsRef<[u8]>],
    events: &[(T, Option<Value>)],
    context: &V3DirectDsmlContext,
) -> V3DirectDsmlRewriteResult {
    use routecodex_v3_sse::SseField;
    let declarations = super::harvest::context_declarations(context);
    if declarations.is_empty() {
        return Ok(None);
    }
    let mut full_content = String::new();
    let mut base_id = String::from("chatcmpl_direct");
    let mut base_model: Option<Value> = None;
    let mut base_created: Option<Value> = None;
    let mut max_native_tc_index: Option<u64> = None;
    let mut first_content_pos: Option<usize> = None;
    let mut finish_pos: Option<usize> = None;

    for (idx, (_, value)) in events.iter().enumerate() {
        let Some(v) = value.as_ref() else {
            continue;
        };
        if let Some(id) = v.get("id").and_then(Value::as_str) {
            base_id = id.to_string();
        }
        if base_model.is_none() {
            base_model = v.get("model").cloned();
        }
        if base_created.is_none() {
            base_created = v.get("created").cloned();
        }
        let Some(choice) = v.pointer("/choices/0") else {
            continue;
        };
        if let Some(delta_content) = choice.pointer("/delta/content").and_then(Value::as_str) {
            if first_content_pos.is_none() {
                first_content_pos = Some(idx);
            }
            full_content.push_str(delta_content);
        }
        if let Some(tcs) = choice
            .pointer("/delta/tool_calls")
            .and_then(Value::as_array)
        {
            for tc in tcs {
                let tc_idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0);
                max_native_tc_index = Some(max_native_tc_index.map_or(tc_idx, |m| m.max(tc_idx)));
            }
        }
        if choice.get("finish_reason").is_some_and(|fr| !fr.is_null()) {
            finish_pos = Some(idx);
        }
    }

    if full_content.is_empty() {
        return Ok(None);
    }
    let scan = crate::tool_markup::scan_tool_markup(&full_content, declarations);
    if scan.incomplete_tool_invocation {
        return Err(V3DirectResponseHookFailure::UnharvestableToolMarkup);
    }
    let has_calls = scan.segments.iter().any(|seg| {
        matches!(
            seg,
            crate::tool_markup::ToolMarkupSegment::Calls(calls) if !calls.is_empty()
        )
    });
    if !has_calls && !scan.removed_label && !scan.opener_label {
        return Ok(None);
    }

    let mut kept_text = String::new();
    let mut harvested_calls = Vec::new();
    for seg in scan.segments {
        match seg {
            crate::tool_markup::ToolMarkupSegment::Text(t) => kept_text.push_str(t),
            crate::tool_markup::ToolMarkupSegment::Calls(calls) => {
                for call in calls {
                    if declarations.get(call.wire_name).is_none() {
                        continue;
                    }
                    let call_id = call
                        .call_id
                        .map(str::to_owned)
                        .unwrap_or_else(|| fresh_id("call"));
                    harvested_calls.push((call_id, call.wire_name.to_string(), call.arguments));
                }
            }
        }
    }

    let make_chunk = |delta: Value, finish_reason: Value| -> Option<Vec<u8>> {
        let mut obj = json!({
            "id": base_id,
            "object": "chat.completion.chunk",
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": finish_reason,
            }]
        });
        if let Some(m) = &base_model {
            obj["model"] = m.clone();
        }
        if let Some(c) = &base_created {
            obj["created"] = c.clone();
        }
        encode_fields(vec![SseField::Named {
            name: "data".into(),
            value: obj.to_string(),
        }])
    };

    let mut output = Vec::new();
    let mut injected = false;
    let mut rewritten_finish_pos: Option<usize> = None;
    let inject_harvested = |out: &mut Vec<Vec<u8>>| {
        if !kept_text.is_empty() {
            if let Some(bytes) = make_chunk(json!({"content": kept_text}), Value::Null) {
                out.push(bytes);
            }
        }
        let start_idx = max_native_tc_index.map_or(0, |m| m + 1);
        for (offset, (cid, name, args)) in harvested_calls.iter().enumerate() {
            if let Some(bytes) = make_chunk(
                json!({
                    "tool_calls": [{
                        "index": start_idx + offset as u64,
                        "id": cid,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": args,
                        }
                    }]
                }),
                Value::Null,
            ) {
                out.push(bytes);
            }
        }
    };

    for (idx, (_, value)) in events.iter().enumerate() {
        let Some(v) = value.as_ref() else {
            if let Some(raw) = frames.get(idx) {
                output.push(raw.as_ref().to_vec());
            }
            continue;
        };
        let mut chunk = v.clone();
        let has_content = chunk
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
            .is_some();
        if has_content {
            if let Some(delta_obj) = chunk
                .pointer_mut("/choices/0/delta")
                .and_then(Value::as_object_mut)
            {
                delta_obj.remove("content");
                let has_other_delta = !delta_obj.is_empty();
                let has_finish = chunk
                    .pointer("/choices/0/finish_reason")
                    .is_some_and(|f| !f.is_null());
                if has_other_delta || has_finish {
                    if has_finish
                        && !harvested_calls.is_empty()
                        && chunk
                            .pointer("/choices/0/finish_reason")
                            .and_then(Value::as_str)
                            == Some("stop")
                    {
                        chunk["choices"][0]["finish_reason"] = Value::String("tool_calls".into());
                    }
                    if !injected && Some(idx) == first_content_pos {
                        if !has_finish {
                            if let Some(bytes) = encode_fields(vec![SseField::Named {
                                name: "data".into(),
                                value: chunk.to_string(),
                            }]) {
                                output.push(bytes);
                            }
                            inject_harvested(&mut output);
                            injected = true;
                            continue;
                        }
                    }
                } else {
                    if !injected && Some(idx) == first_content_pos {
                        inject_harvested(&mut output);
                        injected = true;
                    }
                    continue;
                }
            }
        }
        if !injected && Some(idx) == finish_pos {
            inject_harvested(&mut output);
            injected = true;
        }
        if !harvested_calls.is_empty()
            && chunk
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
                == Some("stop")
        {
            chunk["choices"][0]["finish_reason"] = Value::String("tool_calls".into());
        }
        if let Some(bytes) = encode_fields(vec![SseField::Named {
            name: "data".into(),
            value: chunk.to_string(),
        }]) {
            if Some(idx) == finish_pos {
                rewritten_finish_pos = Some(output.len());
            }
            output.push(bytes);
        }
    }
    if !injected {
        inject_harvested(&mut output);
    }
    let clamped_terminal = rewritten_finish_pos
        .unwrap_or_else(|| output.len().saturating_sub(1))
        .min(output.len().saturating_sub(1));
    Ok(Some((output, clamped_terminal)))
}

fn encode_fields(fields: Vec<routecodex_v3_sse::SseField>) -> Option<Vec<u8>> {
    use routecodex_v3_sse::*;
    let decoded = build_v3_sse_transport_in_02_from_fields(fields).ok()?;
    let validated = build_v3_sse_transport_in_03_from_v3_sse_transport_in_02(decoded).ok()?;
    Some(build_v3_sse_transport_out_04_from_v3_sse_transport_in_03(&validated).into_bytes())
}

fn push_event(output: &mut Vec<Vec<u8>>, sequence: &mut u64, mut event: Value) -> bool {
    use routecodex_v3_sse::*;
    event["sequence_number"] = (*sequence).into();
    *sequence += 1;
    let fields = vec![
        SseField::Named {
            name: "event".into(),
            value: event["type"].as_str().unwrap_or("message").into(),
        },
        SseField::Named {
            name: "data".into(),
            value: event.to_string(),
        },
    ];
    let Some(frame) = encode_fields(fields) else {
        return false;
    };
    output.push(frame);
    true
}

fn emit_item(output: &mut Vec<Vec<u8>>, sequence: &mut u64, index: usize, item: &Value) -> bool {
    let mut added = item.clone();
    added["status"] = "in_progress".into();
    if routecodex_v3_config::table_fsm::contains_key_opt(
        RESPONSES_FUNCTION_CALL_ITEM_TYPES,
        item["type"].as_str(),
    ) {
        added["arguments"] = "".into();
    } else {
        added["content"] = json!([]);
    }
    if !push_event(
        output,
        sequence,
        json!({"type":"response.output_item.added","output_index":index,"item":added}),
    ) {
        return false;
    }
    if routecodex_v3_config::table_fsm::contains_key_opt(
        RESPONSES_FUNCTION_CALL_ITEM_TYPES,
        item["type"].as_str(),
    ) {
        for kind in [
            "response.function_call_arguments.delta",
            "response.function_call_arguments.done",
        ] {
            let mut event = json!({"type":kind,"output_index":index,"item_id":item["id"],"call_id":item["call_id"]});
            event[if kind.ends_with("delta") {
                "delta"
            } else {
                "arguments"
            }] = item["arguments"].clone();
            if !push_event(output, sequence, event) {
                return false;
            }
        }
    } else if let Some(parts) = item["content"].as_array() {
        for (ci, part) in parts.iter().enumerate() {
            let mut added_part = part.clone();
            if routecodex_v3_config::table_fsm::contains_key_opt(
                RESPONSES_TEXT_PART_TYPES,
                part["type"].as_str(),
            ) {
                added_part["text"] = "".into();
            }
            if !push_event(
                output,
                sequence,
                json!({"type":"response.content_part.added","output_index":index,"item_id":item["id"],"content_index":ci,"part":added_part}),
            ) {
                return false;
            }
            if routecodex_v3_config::table_fsm::contains_key_opt(
                RESPONSES_TEXT_PART_TYPES,
                part["type"].as_str(),
            ) {
                if !push_event(
                    output,
                    sequence,
                    json!({"type":"response.output_text.delta","output_index":index,"item_id":item["id"],"content_index":ci,"delta":part["text"]}),
                ) {
                    return false;
                }
                if !push_event(
                    output,
                    sequence,
                    json!({"type":"response.output_text.done","output_index":index,"item_id":item["id"],"content_index":ci,"text":part["text"]}),
                ) {
                    return false;
                }
            }
            if !push_event(
                output,
                sequence,
                json!({"type":"response.content_part.done","output_index":index,"item_id":item["id"],"content_index":ci,"part":part}),
            ) {
                return false;
            }
        }
    }
    push_event(
        output,
        sequence,
        json!({"type":"response.output_item.done","output_index":index,"item":item}),
    )
}

fn emit_items(output: &mut Vec<Vec<u8>>, sequence: &mut u64, plan: &Replacement) {
    for (offset, item) in plan.items.iter().enumerate() {
        let _ = emit_item(output, sequence, plan.start + offset, item);
    }
}

/// Carrier state that already crossed the committed client channel for the
/// items this rewrite harvests. The commit probe holds the tail from the first
/// governed marker on, so only the leading carrier frames of the harvested item
/// can be flushed; everything after them is rewritten here.
#[derive(Default)]
struct DeliveredItem {
    added: bool,
    id: Option<String>,
    parts: HashMap<usize, DeliveredPart>,
    done: bool,
}

#[derive(Default)]
struct DeliveredPart {
    added: bool,
    text: String,
    text_done: bool,
    part_done: bool,
}

/// Carrier event kinds the provider itself used for a harvested item. A
/// provider may stream text as bare deltas without `output_item.added` or
/// `content_part.added`; the continuation must then close that item with the
/// same shapes, or the client would receive an `added` event after text it
/// already aggregated.
#[derive(Default, Clone, Copy)]
struct CarrierKinds {
    part_added: bool,
    delta: bool,
    text_done: bool,
    part_done: bool,
    item_done: bool,
}

fn original_carrier_kinds(
    events: &[(
        routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
        Option<Value>,
    )],
    association: &TerminalAssociation,
    plans: &[Replacement],
) -> HashMap<usize, CarrierKinds> {
    let mut kinds: HashMap<usize, CarrierKinds> = HashMap::new();
    for (_, value) in events.iter() {
        let Some(event) = value.as_ref() else {
            continue;
        };
        let Some(index) = association.event_index(event) else {
            continue;
        };
        if !plans.iter().any(|plan| plan.old == index) {
            continue;
        }
        let slot = kinds.entry(index).or_default();
        if let Some(update) =
            responses_event_rule(event["type"].as_str()).and_then(|rule| rule.carrier_kind)
        {
            apply_carrier_kind_update(update, slot);
        }
    }
    kinds
}

fn delivered_carrier_state(
    events: &[(
        routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
        Option<Value>,
    )],
    flushed: usize,
    association: &TerminalAssociation,
    plans: &[Replacement],
) -> HashMap<usize, DeliveredItem> {
    let mut delivered: HashMap<usize, DeliveredItem> = HashMap::new();
    for (_, value) in events.iter().take(flushed) {
        let Some(event) = value.as_ref() else {
            continue;
        };
        let Some(index) = association.event_index(event) else {
            continue;
        };
        if !plans.iter().any(|plan| plan.old == index) {
            continue;
        }
        let slot = delivered.entry(index).or_default();
        if slot.id.is_none() {
            slot.id = event
                .pointer("/item/id")
                .and_then(Value::as_str)
                .or_else(|| event["item_id"].as_str())
                .map(str::to_owned);
        }
        let content_index = event["content_index"]
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .unwrap_or(0);
        if let Some(update) =
            responses_event_rule(event["type"].as_str()).and_then(|rule| rule.delivered)
        {
            apply_delivered_event_update(update, slot, content_index, event);
        }
    }
    delivered
}

/// Emit one plan where the provider stream left it. A plan whose leading
/// carrier frames were already flushed continues from the delivered text and
/// part state instead of repeating it, so every frame the client saw stays
/// byte-identical while the terminal snapshot keeps the full planned output.
/// The continuation repeats only the carrier kinds the provider itself used for
/// that item: a provider that streams bare deltas without `output_item.added`
/// or `content_part.added` gets the same bare shape back, never an `added`
/// event after text the client already aggregated.
fn resume_emitted_items(
    output: &mut Vec<Vec<u8>>,
    sequence: &mut u64,
    plan: &Replacement,
    delivered: Option<&DeliveredItem>,
    kinds: Option<&CarrierKinds>,
) -> bool {
    let Some(delivered) =
        delivered.filter(|delivered| delivered.added || !delivered.parts.is_empty())
    else {
        emit_items(output, sequence, plan);
        return true;
    };
    let kinds = kinds.copied().unwrap_or_default();
    let Some(first) = plan.items.first() else {
        return true;
    };
    if first["type"] != "message"
        || delivered
            .id
            .as_deref()
            .is_some_and(|id| first["id"].as_str() != Some(id))
    {
        return false;
    }
    let index = plan.start;
    for (content_index, part) in first["content"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let part_state = delivered.parts.get(&content_index);
        if kinds.part_added && !part_state.is_some_and(|part_state| part_state.added) {
            let mut added_part = part.clone();
            if routecodex_v3_config::table_fsm::contains_key_opt(
                RESPONSES_TEXT_PART_TYPES,
                part["type"].as_str(),
            ) {
                added_part["text"] = "".into();
            }
            if !push_event(
                output,
                sequence,
                json!({"type":"response.content_part.added","output_index":index,"item_id":first["id"],"content_index":content_index,"part":added_part}),
            ) {
                return false;
            }
        }
        if routecodex_v3_config::table_fsm::contains_key_opt(
            RESPONSES_TEXT_PART_TYPES,
            part["type"].as_str(),
        ) {
            let text = part["text"].as_str().unwrap_or_default();
            let Some(remaining) =
                text.strip_prefix(part_state.map_or("", |part_state| part_state.text.as_str()))
            else {
                return false;
            };
            if !remaining.is_empty()
                && (!kinds.delta
                    || !push_event(
                        output,
                        sequence,
                        json!({"type":"response.output_text.delta","output_index":index,"item_id":first["id"],"content_index":content_index,"delta":remaining}),
                    ))
            {
                return false;
            }
            if kinds.text_done
                && !part_state.is_some_and(|part_state| part_state.text_done)
                && !push_event(
                    output,
                    sequence,
                    json!({"type":"response.output_text.done","output_index":index,"item_id":first["id"],"content_index":content_index,"text":text}),
                )
            {
                return false;
            }
        }
        if kinds.part_done
            && !part_state.is_some_and(|part_state| part_state.part_done)
            && !push_event(
                output,
                sequence,
                json!({"type":"response.content_part.done","output_index":index,"item_id":first["id"],"content_index":content_index,"part":part}),
            )
        {
            return false;
        }
    }
    if kinds.item_done
        && !delivered.done
        && !push_event(
            output,
            sequence,
            json!({"type":"response.output_item.done","output_index":index,"item":first}),
        )
    {
        return false;
    }
    for (offset, item) in plan.items.iter().enumerate().skip(1) {
        if !emit_item(output, sequence, plan.start + offset, item) {
            return false;
        }
    }
    true
}
