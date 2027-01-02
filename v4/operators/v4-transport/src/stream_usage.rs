// @chip:circuit-pure
//! Pure token usage and finish-reason accumulation across OpenAI Chat,
//! Responses, Anthropic Messages, and Gemini response/SSE JSON payloads.

use crate::http_client::StreamUsageSummary;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::Value;

const ANTHROPIC_USAGE_TYPES: &[&str] = &["message", "message_start", "message_delta"];

const RESPONSE_TERMINAL_STATUSES: &[&str] = &[
    "completed",
    "incomplete",
    "failed",
    "max_output_tokens",
    "content_filter",
];

#[derive(Debug, Default, Clone)]
pub(crate) struct StreamUsageAccumulator {
    finish_reason: Option<String>,
    input_tokens: Option<u64>,
    anthropic_input_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_creation_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cached_tokens: Option<u64>,
    total_tokens: Option<u64>,
}

fn is_anthropic_usage_shape(value: &Value, usage: &Value) -> bool {
    let has_prompt = cmp::is_some(&usage.get("prompt_tokens").and_then(Value::as_u64));
    let has_cache_read = cmp::is_some(&usage.get("cache_read_input_tokens").and_then(Value::as_u64));
    let has_cache_create =
        cmp::is_some(&usage.get("cache_creation_input_tokens").and_then(Value::as_u64));
    let type_is_ant = value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| lut::lookup_unique(ANTHROPIC_USAGE_TYPES, |c| cmp::eq(*c, t)).is_ok());
    let has_msg = cmp::is_some(&value.get("message"));
    logic::and(
        logic::not(has_prompt),
        logic::or4(has_cache_read, has_cache_create, type_is_ant, has_msg),
    )
}

fn extract_finish_reason(value: &Value) -> Option<&str> {
    let chat_reason = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str);
    let gemini_reason = value
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("finishReason"))
        .and_then(Value::as_str);
    let delta_stop = value
        .get("delta")
        .and_then(|d| d.get("stop_reason"))
        .and_then(Value::as_str);
    let top_stop = value.get("stop_reason").and_then(Value::as_str);
    let nested_resp = value
        .get("response")
        .and_then(|r| {
            r.get("incomplete_details")
                .and_then(|d| d.get("reason"))
                .and_then(Value::as_str)
                .or_else(|| r.get("status").and_then(Value::as_str))
        })
        .filter(|s| lut::lookup_unique(RESPONSE_TERMINAL_STATUSES, |c| cmp::eq(*c, *s)).is_ok());
    let top_resp = mux::gate_opt(
        cmp::eq(value.get("object").and_then(Value::as_str), Some("response")),
        value,
    )
    .and_then(|v| {
        v.get("incomplete_details")
            .and_then(|d| d.get("reason"))
            .and_then(Value::as_str)
            .or_else(|| v.get("status").and_then(Value::as_str))
            .filter(|s| logic::not(s.is_empty()))
    });
    chat_reason
        .or(gemini_reason)
        .or(delta_stop)
        .or(top_stop)
        .or(nested_resp)
        .or(top_resp)
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
}

impl StreamUsageAccumulator {
    fn observe_standard_usage(&mut self, value: &Value, u: &Value) {
        let is_ant = is_anthropic_usage_shape(value, u);
        let prompt = u.get("prompt_tokens").and_then(Value::as_u64);
        let inp = u.get("input_tokens").and_then(Value::as_u64);
        prompt.into_iter().for_each(|p| self.input_tokens = Some(p));
        mux::gate_opt(prompt.is_none(), inp)
            .flatten()
            .into_iter()
            .for_each(|val| {
                mux::mux2_lazy(
                    is_ant,
                    &mut *self,
                    |s| s.anthropic_input_tokens = Some(val),
                    |s| s.input_tokens = Some(val),
                );
            });
        self.cache_read_tokens = u
            .get("cache_read_input_tokens")
            .and_then(Value::as_u64)
            .or(self.cache_read_tokens);
        self.cache_creation_tokens = u
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
            .or(self.cache_creation_tokens);
        self.output_tokens = u
            .get("completion_tokens")
            .or_else(|| u.get("output_tokens"))
            .and_then(Value::as_u64)
            .or(self.output_tokens);
        self.cached_tokens = u
            .get("prompt_tokens_details")
            .or_else(|| u.get("input_tokens_details"))
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
            .or(self.cached_tokens);
        self.total_tokens = u
            .get("total_tokens")
            .and_then(Value::as_u64)
            .or(self.total_tokens);
    }

    fn observe_gemini_usage(&mut self, meta: &Value) {
        self.input_tokens = meta
            .get("promptTokenCount")
            .and_then(Value::as_u64)
            .or(self.input_tokens);
        self.output_tokens = meta
            .get("candidatesTokenCount")
            .and_then(Value::as_u64)
            .or(self.output_tokens);
        self.total_tokens = meta
            .get("totalTokenCount")
            .and_then(Value::as_u64)
            .or(self.total_tokens);
        self.cached_tokens = meta
            .get("cachedContentTokenCount")
            .and_then(Value::as_u64)
            .or(self.cached_tokens);
    }

    pub(crate) fn observe_value(&mut self, value: &Value) {
        value
            .get("response")
            .and_then(|r| r.get("usage"))
            .or_else(|| value.get("message").and_then(|m| m.get("usage")))
            .or_else(|| value.get("usage"))
            .filter(|v| v.is_object())
            .into_iter()
            .for_each(|u| self.observe_standard_usage(value, u));
        value
            .get("usageMetadata")
            .filter(|v| v.is_object())
            .into_iter()
            .for_each(|meta| self.observe_gemini_usage(meta));
        extract_finish_reason(value)
            .into_iter()
            .for_each(|reason| self.finish_reason = Some(reason.to_owned()));
    }

    pub(crate) fn finish(&self) -> StreamUsageSummary {
        let uses_ant_split = logic::and(
            self.input_tokens.is_none(),
            logic::or3(
                cmp::is_some(&self.anthropic_input_tokens),
                cmp::is_some(&self.cache_read_tokens),
                cmp::is_some(&self.cache_creation_tokens),
            ),
        );
        let eff_ant_in = self.anthropic_input_tokens.map(|uncached| {
            uncached
                .saturating_add(self.cache_read_tokens.unwrap_or(0))
                .saturating_add(self.cache_creation_tokens.unwrap_or(0))
        });
        let input_tokens = mux::mux2(uses_ant_split, eff_ant_in, self.input_tokens);
        let cached_tokens = mux::mux2(uses_ant_split, self.cache_read_tokens, self.cached_tokens);
        let total_tokens = self.total_tokens.or_else(|| {
            input_tokens
                .zip(self.output_tokens)
                .map(|(i, o)| i.saturating_add(o))
        });
        StreamUsageSummary {
            finish_reason: self.finish_reason.clone(),
            input_tokens,
            output_tokens: self.output_tokens,
            cached_tokens,
            total_tokens,
        }
    }
}

/// Extract usage and finish metadata from a buffered OpenAI Chat, Responses,
/// Anthropic Messages, or Gemini JSON response.
pub fn extract_usage_from_value(value: &Value) -> StreamUsageSummary {
    let mut acc = StreamUsageAccumulator::default();
    acc.observe_value(value);
    acc.finish()
}
