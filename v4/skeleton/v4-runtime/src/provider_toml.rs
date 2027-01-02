// @chip:circuit-pure
//! Pure TOML inline API-key masking, placeholder restoration, secret scrubbing, and reply shaping.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::Value;
use v4_config::ConfigManifest;
use v4_ontology::sealed::ProviderId;
use v4_router::HealthStore;

use crate::access_log::sanitize_error_hint;
use crate::slot_store::SlotStore;
use crate::webui::build_providers_json;

pub(crate) const MASK_PLACEHOLDER: &str = "***";
pub(crate) const PROVIDER_FILE_NAME: &str = "config.v2.toml";
const MAX_REPLY_PREVIEW_CHARS: usize = 200;
const INLINE_KEY_FIELDS: &[&str] = &["api_key", "apiKey"];
const IDENT_BOUNDARY_CHARS: &[char] = &[' ', '\t', '{', ',', '.'];

type KeyMatch = (usize, &'static str, usize, usize, char);

pub(crate) fn extract_provider_summary(
    manifest: &ConfigManifest,
    health: &HealthStore,
    slots: &SlotStore,
    pid: &ProviderId,
) -> Option<Value> {
    let payload = build_providers_json(manifest, health, slots);
    payload
        .get("providers")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .filter(|row| cmp::eq(row.get("id").and_then(Value::as_str), Some(pid.as_str())))
                .next()
                .cloned()
        })
}

fn is_ident_boundary(ch: Option<char>) -> bool {
    ch.map_or(true, |c| IDENT_BOUNDARY_CHARS.contains(&c))
}

fn find_double_quoted_end(bytes: &[u8], start: usize) -> Option<usize> {
    let flow = bytes[start + 1..].iter().enumerate().try_fold(false, |esc, (i, &b)| {
        let is_bs = cmp::eq(b, b'\\');
        let is_q = cmp::eq(b, b'"');
        mux::priority_mux(
            [
                (esc, ControlFlow::Continue(false)),
                (is_bs, ControlFlow::Continue(true)),
                (is_q, ControlFlow::Break(start + 1 + i)),
            ],
            ControlFlow::Continue(false),
        )
    });
    flow.break_value()
}

fn find_single_quoted_end(bytes: &[u8], start: usize) -> Option<usize> {
    bytes[start + 1..]
        .iter()
        .enumerate()
        .try_fold((), |(), (i, &b)| {
            mux::mux2(
                cmp::eq(b, b'\''),
                ControlFlow::Break(start + 1 + i),
                ControlFlow::Continue(()),
            )
        })
        .break_value()
}

fn find_quoted_span(s: &str, start: usize) -> Option<(usize, usize, char)> {
    let bytes = s.as_bytes();
    let quote = *bytes.get(start)?;
    let is_double = cmp::eq(quote, b'"');
    let is_single = cmp::eq(quote, b'\'');
    mux::gate_opt(logic::or(is_double, is_single), quote).and_then(|q| {
        let end = mux::mux2_lazy(
            is_double,
            bytes,
            |bs| find_double_quoted_end(bs, start),
            |bs| find_single_quoted_end(bs, start),
        )?;
        Some((start + 1, end, q as char))
    })
}

fn has_prefix_hash(prefix: &str) -> bool {
    logic::and3(
        prefix.contains('#'),
        !prefix.contains('"'),
        !prefix.contains('\''),
    )
}

fn try_parse_kv_at(line: &str, idx: usize, field: &str) -> Option<(usize, usize, usize, char)> {
    let prev = line[..idx].chars().next_back();
    let after_key = idx + field.len();
    let after_eq = mux::gate_opt(is_ident_boundary(prev), line.get(after_key..)?)?
        .trim_start_matches([' ', '\t'])
        .strip_prefix('=')?;
    let val_trimmed = after_eq.trim_start_matches([' ', '\t']);
    let cursor = line.len().saturating_sub(val_trimmed.len());
    let (val_start, val_end, quote) = find_quoted_span(line, cursor)?;
    Some((idx, val_start, val_end, quote))
}

fn find_key_value_span(line: &str, from: usize, field: &str) -> Option<(usize, usize, usize, char)> {
    let flow = line
        .match_indices(field)
        .filter(|(idx, _)| cmp::ge(*idx, from))
        .try_fold((), |(), (idx, _)| {
            let blocked = has_prefix_hash(&line[..idx]);
            mux::mux2_lazy(
                blocked,
                (),
                |()| ControlFlow::Break(None),
                |()| {
                    mux::mux_opt_lazy(
                        try_parse_kv_at(line, idx, field),
                        |span| ControlFlow::Break(Some(span)),
                        || ControlFlow::Continue(()),
                    )
                },
            )
        });
    flow.break_value().flatten()
}

fn extract_inline_alias(line: &str) -> Option<String> {
    let (_, val_start, val_end, _) = find_key_value_span(line, 0, "alias")?;
    let val = line[val_start..val_end].trim();
    mux::gate_opt(!val.is_empty(), val.to_owned())
}

fn parse_section_header(trimmed: &str) -> Option<&str> {
    trimmed
        .strip_prefix("[[")
        .and_then(|s| s.strip_suffix("]]"))
        .or_else(|| trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')))
        .map(str::trim)
}

fn next_key_match(line: &str, from: usize) -> Option<KeyMatch> {
    INLINE_KEY_FIELDS
        .iter()
        .filter_map(|&field| {
            find_key_value_span(line, from, field)
                .map(|(k_idx, vs, ve, q)| (k_idx, field, vs, ve, q))
        })
        .min_by_key(|m| m.0)
}

fn key_matches_in_line(line: &str) -> Vec<KeyMatch> {
    let mut cursor = 0usize;
    std::iter::from_fn(|| {
        let found = next_key_match(line, cursor)?;
        cursor = found.3.saturating_add(1);
        Some(found)
    })
    .collect()
}

fn slot_key(section: &str, alias: Option<&str>, idx: usize, field: &str) -> String {
    mux::mux_opt_lazy(
        alias,
        |a| format!("{section}|alias={a}|{field}"),
        || format!("{section}|#{idx}|{field}"),
    )
}

struct KeyLineCtx {
    section: String,
    block_alias: Option<String>,
    section_idx: usize,
}

impl KeyLineCtx {
    fn new() -> Self {
        Self {
            section: String::new(),
            block_alias: None,
            section_idx: 0,
        }
    }

    fn observe_line(&mut self, line: &str) -> Option<String> {
        let hdr = parse_section_header(line.trim()).map(str::to_owned);
        let (section, block_alias, section_idx, alias) = mux::mux_opt_lazy(
            hdr,
            |h| (h, None, 0usize, None),
            || {
                let inline_alias = extract_inline_alias(line);
                let set_block = logic::and(inline_alias.is_some(), !line.contains('{'));
                let next_block = mux::mux2_lazy(
                    set_block,
                    inline_alias.clone(),
                    |a| a,
                    |_| self.block_alias.clone(),
                );
                let active = inline_alias.or_else(|| self.block_alias.clone());
                (self.section.clone(), next_block, self.section_idx, active)
            },
        );
        self.section = section;
        self.block_alias = block_alias;
        self.section_idx = section_idx;
        alias
    }

    fn next_slot_key(&mut self, alias: Option<&str>, field: &str) -> String {
        let key = slot_key(&self.section, alias, self.section_idx, field);
        self.section_idx += 1;
        key
    }
}

fn split_line_ending(chunk: &str) -> (&str, &str) {
    chunk.strip_suffix('\n').map_or((chunk, ""), |l| (l, "\n"))
}

fn mask_line(line: &str) -> String {
    let matches = key_matches_in_line(line);
    let (mut out, cursor) =
        matches
            .into_iter()
            .fold((String::with_capacity(line.len()), 0usize), |(mut acc, cur), (_, _, vs, ve, _)| {
                acc.push_str(&line[cur..vs]);
                acc.push_str(MASK_PLACEHOLDER);
                (acc, ve)
            });
    out.push_str(&line[cursor..]);
    out
}

/// Replace every inline `api_key = "..."` / `apiKey = "..."` literal with `"***"`.
pub fn mask_inline_api_keys(raw: &str) -> String {
    raw.split_inclusive('\n')
        .fold(String::with_capacity(raw.len()), |mut out, chunk| {
            let (line, ending) = split_line_ending(chunk);
            let is_comment = line.trim_start().starts_with('#');
            let rendered = mux::mux2_lazy(is_comment, line, str::to_owned, mask_line);
            out.push_str(&rendered);
            out.push_str(ending);
            out
        })
}

fn record_existing_match(
    ctx: &mut KeyLineCtx,
    map: &mut BTreeMap<String, Option<String>>,
    all_secrets: &mut Vec<String>,
    alias: Option<&str>,
    field: &str,
    value: &str,
) {
    let is_mask = cmp::eq(value, MASK_PLACEHOLDER);
    mux::mux2_lazy(
        is_mask,
        (ctx, map, all_secrets),
        |(c, _, _)| {
            c.section_idx += 1;
        },
        |(c, m, secrets)| {
            let key = c.next_slot_key(alias, field);
            m.entry(key)
                .and_modify(|slot| *slot = None)
                .or_insert_with(|| Some(value.to_owned()));
            secrets.extend(mux::gate_opt(!value.is_empty(), value.to_owned()));
        },
    );
}

pub(crate) fn collect_existing_api_keys(
    existing: &str,
) -> (BTreeMap<String, Option<String>>, Vec<String>) {
    let (_, map, secrets) = existing.lines().fold(
        (KeyLineCtx::new(), BTreeMap::new(), Vec::new()),
        |(mut ctx, mut map, mut secrets), line| {
            let trimmed = line.trim();
            let skip = logic::or(trimmed.is_empty(), trimmed.starts_with('#'));
            mux::mux2_lazy(
                skip,
                (&mut ctx, &mut map, &mut secrets),
                |_| {},
                |(c, m, s)| {
                    let alias = c.observe_line(line);
                    key_matches_in_line(line).into_iter().for_each(|(_, field, vs, ve, _)| {
                        record_existing_match(c, m, s, alias.as_deref(), field, &line[vs..ve]);
                    });
                },
            );
            (ctx, map, secrets)
        },
    );
    (map, secrets)
}

fn resolve_placeholder(
    existing_map: &BTreeMap<String, Option<String>>,
    key: &str,
) -> Result<String, String> {
    mux::mux_opt_lazy(
        existing_map.get(key),
        |slot| {
            mux::mux_opt_lazy(
                slot.as_deref(),
                |orig| Ok(orig.to_owned()),
                || Err(format!("API_KEY_PLACEHOLDER_AMBIGUOUS: duplicate key `{key}`")),
            )
        },
        || Err(format!("API_KEY_PLACEHOLDER_UNMATCHED: no existing secret matches `{key}`")),
    )
}

fn restore_line(
    ctx: &mut KeyLineCtx,
    existing_map: &BTreeMap<String, Option<String>>,
    line: &str,
) -> Result<String, String> {
    let alias = ctx.observe_line(line);
    let matches = key_matches_in_line(line);
    let (mut out, cursor) = matches.into_iter().try_fold(
        (String::with_capacity(line.len()), 0usize),
        |(mut acc, cur), (_, field, vs, ve, _)| {
            let value = &line[vs..ve];
            acc.push_str(&line[cur..vs]);
            let key = ctx.next_slot_key(alias.as_deref(), field);
            let replacement = mux::mux2_lazy(
                cmp::eq(value, MASK_PLACEHOLDER),
                (&key, value),
                |(k, _)| resolve_placeholder(existing_map, k),
                |(_, v)| Ok(v.to_owned()),
            )?;
            acc.push_str(&replacement);
            Ok::<_, String>((acc, ve))
        },
    )?;
    out.push_str(&line[cursor..]);
    Ok(out)
}

/// Restore inline `api_key`/`apiKey` `"***"` placeholders from matching entries in `existing`.
pub fn restore_masked_api_keys(existing: &str, proposed: &str) -> Result<String, String> {
    let (existing_map, _) = collect_existing_api_keys(existing);
    let (_, out) = proposed.split_inclusive('\n').try_fold(
        (KeyLineCtx::new(), String::with_capacity(proposed.len())),
        |(mut ctx, mut acc), chunk| {
            let (line, ending) = split_line_ending(chunk);
            let trimmed = line.trim();
            let skip = logic::or(trimmed.is_empty(), trimmed.starts_with('#'));
            let rendered = mux::mux2_lazy(
                skip,
                line,
                |l| Ok::<_, String>(l.to_owned()),
                |l| restore_line(&mut ctx, &existing_map, l),
            )?;
            acc.push_str(&rendered);
            acc.push_str(ending);
            Ok::<_, String>((ctx, acc))
        },
    )?;
    Ok(out)
}

pub(crate) fn scrub_secrets(raw: &str, secrets: &[String]) -> String {
    secrets.iter().fold(raw.to_owned(), |acc, secret| {
        let should_scrub = logic::and(!secret.is_empty(), acc.contains(secret.as_str()));
        mux::mux2_lazy(
            should_scrub,
            acc,
            |a| a.replace(secret.as_str(), "[redacted]"),
            |a| a,
        )
    })
}

pub(crate) fn extract_reply_preview(body: &Value, secret: &str) -> Option<String> {
    let raw = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .or_else(|| {
            body.get("output")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    arr.iter()
                        .filter(|it| cmp::eq(it.get("type").and_then(Value::as_str), Some("message")))
                        .next()
                })
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
                .and_then(|parts| parts.iter().find_map(|p| p.get("text").and_then(Value::as_str)))
        })?;
    let scrubbed = mux::mux2_lazy(
        !secret.is_empty(),
        raw,
        |r| r.replace(secret, "[redacted]"),
        str::to_owned,
    );
    let preview: String = scrubbed.trim().chars().take(MAX_REPLY_PREVIEW_CHARS).collect();
    mux::gate_opt(!preview.is_empty(), preview)
}

pub(crate) fn scrub_error_with_secret(raw: &str, secret: &str) -> String {
    let should_scrub = logic::and(!secret.is_empty(), raw.contains(secret));
    let cleaned = mux::mux2_lazy(
        should_scrub,
        raw,
        |r| r.replace(secret, "[redacted]"),
        str::to_owned,
    );
    sanitize_error_hint(&cleaned)
}

pub(crate) fn opt_body_str(body: Option<&Value>, field: &str) -> Option<String> {
    body.and_then(|v| v.get(field))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
