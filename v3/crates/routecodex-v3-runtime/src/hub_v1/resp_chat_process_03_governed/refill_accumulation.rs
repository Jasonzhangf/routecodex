//! refill 累积：把前序轮次的业务条目与 usage 折算进本轮治理后载荷。

use serde_json::{json, Map, Value};

use super::*;

/// Collect the business output items of one execution response, in order.
///
/// Every item shape is kept verbatim, including reasoning items: an earlier
/// round's reasoning is real business content that the final standard result
/// must still carry. Only the continuation *request* replays messages (see
/// `build_v3_chat_process_refill_continuation_request`), because a provider
/// regenerates its own reasoning for the next round and cannot accept an
/// invented reasoning item without source identity.
pub(crate) fn collect_v3_chat_process_business_output_items(
    finalized_response: &Value,
) -> Vec<Value> {
    finalized_response
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Fold one round's business item into the assistant-message shape the
/// continuation replay reads.
///
/// A canonical shape can carry assistant text as a bare `output_text` item:
/// that is what the OpenAI Chat provider canonicalization produces for
/// `message.content`, and the same row the Responses, Gemini and Anthropic
/// canonical shapes wrap inside a `message` item's `content`. The replay folds
/// assistant business content from `message` items, so leaving the bare form
/// untouched silently drops the answer that the next round has to continue.
/// Normalizing here keeps that rule in its single owner rather than teaching
/// every history branch a second item shape.
pub(crate) fn v3_chat_process_refill_history_item(item: Value) -> Value {
    match item.get("type").and_then(Value::as_str) {
        Some("output_text") => json!({
            "type": "message",
            "role": "assistant",
            "content": [item],
        }),
        _ => item,
    }
}

/// Fold prior-round business items and the summed usage into this execution's
/// governed payload, before it is projected to the client protocol.
///
/// Only a refill round calls this: the continuation decision already proved
/// this execution produced no real tool call, so prior rounds carry message
/// business content only. The last execution stays authoritative for its own
/// item order, status and terminal fields; prior items only extend the front of
/// `output`.
pub(crate) fn apply_v3_chat_process_refill_accumulation(
    finalized_response: &mut Value,
    accumulated_items: &[Value],
    accumulated_usage: Option<&V3RuntimeUsageSummary>,
) {
    if accumulated_items.is_empty() {
        return;
    }
    // The delivered total must cover every round, so the final execution's own
    // usage is folded in here before write-back.
    let mut total = accumulated_usage.cloned();
    accumulate_v3_chat_process_refill_usage(
        &mut total,
        super::responses_relay_runtime::extract_v3_runtime_usage_summary(finalized_response),
    );
    merge_v3_chat_process_refill_output_items(finalized_response, accumulated_items);
    if let Some(total) = total.as_ref() {
        write_v3_chat_process_refill_usage(finalized_response, total);
    }
}

/// Merge prior-round business items in front of the last execution's output.
///
/// The last execution stays authoritative for its own item order, ids, status
/// and terminal fields; accumulated items only extend the front of `output`.
/// A missing or non-array `output` is left untouched.
pub(crate) fn merge_v3_chat_process_refill_output_items(
    finalized_response: &mut Value,
    accumulated: &[Value],
) {
    let Some(output) = finalized_response
        .get_mut("output")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    if accumulated.is_empty() {
        return;
    }
    let existing = std::mem::take(output);
    output.extend(accumulated.iter().cloned());
    output.extend(existing);
    rebase_v3_chat_process_refill_candidate_output_indices(finalized_response, accumulated.len());
}

/// Keep the native Gemini candidate association valid after the merge.
///
/// A Gemini provider response records which `output` positions each candidate
/// produced (`gemini_candidate_outcomes[].output_indices`), and the native
/// Gemini client projection emits business content by following those
/// positions. Prepending prior rounds therefore has two consequences: every
/// index of this round moves past the prepended prefix, and the prefix itself
/// must stay reachable or the earlier rounds would never reach the client.
/// The prefix joins the first candidate, which is the candidate a Gemini
/// client reads as the answer.
fn rebase_v3_chat_process_refill_candidate_output_indices(
    finalized_response: &mut Value,
    prepended: usize,
) {
    if prepended == 0 {
        return;
    }
    let Some(outcomes) = finalized_response
        .get_mut("gemini_candidate_outcomes")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for (position, outcome) in outcomes.iter_mut().enumerate() {
        let Some(indices) = outcome
            .get_mut("output_indices")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let mut rebased: Vec<Value> = if position == 0 {
            (0..prepended).map(|index| json!(index)).collect()
        } else {
            Vec::new()
        };
        rebased.extend(indices.iter().filter_map(|index| {
            index
                .as_u64()
                .map(|value| json!(value as usize + prepended))
        }));
        *indices = rebased;
    }
}

/// Each final output lists the pre-transformation positions it derives from.
/// Update the sole candidate business extension at the transformation owner;
/// no identity markers or copied responses travel through the payload.
pub(crate) fn remap_v3_response_candidate_output_indices(
    payload: &mut Value,
    output_sources: &[Vec<usize>],
) {
    let Some(outcomes) = payload
        .get_mut("gemini_candidate_outcomes")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for outcome in outcomes {
        let Some(indices) = outcome
            .get_mut("output_indices")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let final_indices = output_sources
            .iter()
            .enumerate()
            .filter(|(_, sources)| {
                sources.iter().any(|source| {
                    indices
                        .iter()
                        .any(|index| index.as_u64() == Some(*source as u64))
                })
            })
            .map(|(index, _)| json!(index))
            .collect();
        *indices = final_indices;
    }
}

/// Accumulate one completed refill round's usage into the running summary.
///
/// Missing stays missing: a field absent in any merged round becomes `None`
/// and is never fabricated as 0.
///
/// `None` therefore never means "the chain has no usage": it only means no
/// completed round has been merged yet. A round that completed with no usage
/// evidence at all still marks the chain as observed, so a later round's
/// numbers cannot be read as the whole chain's totals.
pub(crate) fn accumulate_v3_chat_process_refill_usage(
    accumulated: &mut Option<V3RuntimeUsageSummary>,
    round: Option<V3RuntimeUsageSummary>,
) {
    let Some(round) = round else {
        // One completed round was observed and carried no usage evidence: every
        // field is unknown for the chain. Keeping `Some(default)` records that
        // fact instead of leaving the state indistinguishable from "not
        // started", which would let the next round be adopted as round one.
        *accumulated = Some(V3RuntimeUsageSummary::default());
        return;
    };
    let Some(accumulated) = accumulated.as_mut() else {
        *accumulated = Some(round);
        return;
    };
    for (current, value) in [
        (&mut accumulated.input_tokens, round.input_tokens),
        (&mut accumulated.output_tokens, round.output_tokens),
        (&mut accumulated.total_tokens, round.total_tokens),
        (&mut accumulated.cached_tokens, round.cached_tokens),
        (
            &mut accumulated.cache_read_input_tokens,
            round.cache_read_input_tokens,
        ),
        (
            &mut accumulated.cache_creation_input_tokens,
            round.cache_creation_input_tokens,
        ),
    ] {
        *current = match (*current, value) {
            (Some(current), Some(value)) => Some(current.saturating_add(value)),
            _ => None,
        };
    }
}

/// Write an accumulated usage summary into a finalized response.
///
/// Only fields that are actually `Some` are written. The object is rebuilt from
/// the accumulated evidence so a field missing in any round never reappears
/// from the last round's usage.
pub(crate) fn write_v3_chat_process_refill_usage(
    finalized_response: &mut Value,
    usage: &V3RuntimeUsageSummary,
) {
    let Some(response_object) = finalized_response.as_object_mut() else {
        return;
    };
    let mut usage_object = Map::new();
    if let Some(value) = usage.input_tokens {
        usage_object.insert("input_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.output_tokens {
        usage_object.insert("output_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.total_tokens {
        usage_object.insert("total_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.cached_tokens {
        usage_object.insert(
            "input_tokens_details".to_string(),
            json!({"cached_tokens": value}),
        );
    }
    if let Some(value) = usage.cache_read_input_tokens {
        usage_object.insert("cache_read_input_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.cache_creation_input_tokens {
        usage_object.insert(
            "cache_creation_input_tokens".to_string(),
            Value::from(value),
        );
    }
    if usage_object.is_empty() {
        // No observed field: keep usage absent rather than fabricating 0s.
        response_object.remove("usage");
    } else {
        response_object.insert("usage".to_string(), Value::Object(usage_object));
    }
}
