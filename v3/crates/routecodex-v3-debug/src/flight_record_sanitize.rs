//! Persistence-only sanitization. Errors never contain source bytes.
use serde_json::Value;
use std::collections::{BTreeMap, HashSet, VecDeque};

const REDACTED: &str = "[REDACTED]";

const ALNUM_LOWER_TABLE: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut i = b'0' as usize;
    while i <= b'9' as usize {
        table[i] = i as u8;
        i += 1;
    }
    i = b'A' as usize;
    while i <= b'Z' as usize {
        table[i] = (i as u8) + 32;
        i += 1;
    }
    i = b'a' as usize;
    while i <= b'z' as usize {
        table[i] = i as u8;
        i += 1;
    }
    table
};

// @table:decisions object=CredentialFieldClassification module=debug
const CREDENTIAL_FIELD_EXACT: &[(&str, &str)] = &[
    ("authorization", "authorization"),
    ("proxyauthorization", "proxyauthorization"),
    ("cookie", "cookie"),
    ("setcookie", "setcookie"),
    ("apikey", "apikey"),
    ("xapikey", "xapikey"),
    ("accesstoken", "accesstoken"),
    ("refreshtoken", "refreshtoken"),
    ("idtoken", "idtoken"),
    ("token", "token"),
    ("clientsecret", "clientsecret"),
    ("password", "password"),
    ("credential", "credential"),
    ("credentials", "credentials"),
    ("authentication", "authentication"),
    ("authenticationdiagnostics", "authenticationdiagnostics"),
];

// @table:decisions object=CredentialFieldClassification module=debug
const CREDENTIAL_FIELD_EXCLUDED: &[(&str, &str)] = &[("keyalias", "keyalias")];

// @table:decisions object=CredentialFieldClassification module=debug
const CREDENTIAL_FIELD_SUFFIXES: &[(&str, &str)] =
    &[("token", "token"), ("secret", "secret"), ("key", "key")];

// @table:decisions object=GenericQuerySecret module=debug
const GENERIC_QUERY_SECRETS: &[(&str, &str)] = &[
    ("key", "key"),
    ("secret", "secret"),
    ("signature", "signature"),
    ("sig", "sig"),
    ("x-amz-credential", "x-amz-credential"),
    ("x-amz-signature", "x-amz-signature"),
];

fn table_contains(table: &[(&str, &str)], candidate: &str) -> bool {
    routecodex_v3_fsm::select(table, |entry| entry.0 == candidate).is_some()
}

pub fn is_credential_field(name: &str) -> bool {
    if name.len() < 3 {
        return false;
    }
    let bytes = name.as_bytes();
    let mut buf = [0u8; 32];
    let mut len = 0usize;
    let mut tail = [0u8; 6];
    let mut tail_len = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let lower = ALNUM_LOWER_TABLE[bytes[i] as usize];
        i += 1;
        if lower != 0 {
            if len < buf.len() {
                buf[len] = lower;
            }
            len += 1;
            if tail_len < 6 {
                tail[tail_len] = lower;
                tail_len += 1;
            } else {
                tail.copy_within(1..6, 0);
                tail[5] = lower;
            }
        }
    }
    if len < 3 {
        return false;
    }
    if len <= 25 {
        let compact = std::str::from_utf8(&buf[..len]).unwrap_or_default();
        if table_contains(CREDENTIAL_FIELD_EXACT, compact) {
            return true;
        }
        if table_contains(CREDENTIAL_FIELD_EXCLUDED, compact) {
            return false;
        }
    }
    let suffix = &tail[..tail_len];
    CREDENTIAL_FIELD_SUFFIXES
        .iter()
        .any(|candidate| suffix.ends_with(candidate.0.as_bytes()))
}

fn is_generic_query_secret(key: &str) -> bool {
    routecodex_v3_fsm::select(GENERIC_QUERY_SECRETS, |entry| {
        key.eq_ignore_ascii_case(entry.0)
    })
    .is_some()
}

const DFA_NODE_LIMIT: usize = 2048;
const DFA_OUTPUT_BIT: u32 = 1 << 31;
const DFA_STATE_MASK: u32 = !DFA_OUTPUT_BIT;

#[derive(Default)]
struct AcNode {
    edges: Vec<(u8, u32)>,
    fail: u32,
    output: Option<usize>,
    dict_fail: u32,
}

#[derive(Default)]
struct MatcherScratch {
    matches: Vec<(usize, usize, usize)>,
    fast_intervals: Vec<(usize, usize)>,
}

/// Multi-pattern byte Aho-Corasick matcher preserving global longest-first
/// (tie-broken lexicographically) non-overlapping replacement semantics.
struct SecretMatcher {
    root_next: [u32; 256],
    dfa: Vec<[u32; 256]>,
    nodes: Vec<AcNode>,
    pattern_lens: Vec<usize>,
}

impl SecretMatcher {
    fn from_secrets(secrets: &HashSet<String>) -> Option<Self> {
        let mut patterns: Vec<&str> = secrets
            .iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        if patterns.is_empty() {
            return None;
        }
        patterns.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        let mut nodes = vec![AcNode::default()];
        let mut pattern_lens = Vec::with_capacity(patterns.len());
        for (rank, pattern) in patterns.iter().enumerate() {
            pattern_lens.push(pattern.len());
            let mut state = 0usize;
            for &byte in pattern.as_bytes() {
                let next = match nodes[state]
                    .edges
                    .binary_search_by_key(&byte, |(edge_byte, _)| *edge_byte)
                {
                    Ok(idx) => nodes[state].edges[idx].1 as usize,
                    Err(idx) => {
                        let new_state = nodes.len() as u32;
                        nodes.push(AcNode::default());
                        nodes[state].edges.insert(idx, (byte, new_state));
                        new_state as usize
                    }
                };
                state = next;
            }
            if nodes[state].output.is_none() {
                nodes[state].output = Some(rank);
            }
        }

        let mut root_next = [0u32; 256];
        let mut queue = VecDeque::new();
        for i in 0..nodes[0].edges.len() {
            let (byte, child) = nodes[0].edges[i];
            root_next[byte as usize] = child;
            queue.push_back(child as usize);
        }

        while let Some(u) = queue.pop_front() {
            let edge_count = nodes[u].edges.len();
            for i in 0..edge_count {
                let (byte, v_u32) = nodes[u].edges[i];
                let v = v_u32 as usize;
                let mut f = nodes[u].fail as usize;
                let next_fail = loop {
                    if f == 0 {
                        break root_next[byte as usize];
                    }
                    if let Some(target) = find_edge(&nodes[f].edges, byte) {
                        break target;
                    }
                    f = nodes[f].fail as usize;
                };
                nodes[v].fail = next_fail;
                let nf = next_fail as usize;
                nodes[v].dict_fail = if nodes[nf].output.is_some() {
                    next_fail
                } else {
                    nodes[nf].dict_fail
                };
                queue.push_back(v);
            }
        }

        let dfa = if nodes.len() <= DFA_NODE_LIMIT {
            let tag = |state: u32| -> u32 {
                let n = &nodes[state as usize];
                if n.output.is_some() || n.dict_fail != 0 {
                    state | DFA_OUTPUT_BIT
                } else {
                    state
                }
            };
            let mut dfa = vec![[0u32; 256]; nodes.len()];
            for (b, &target) in root_next.iter().enumerate() {
                if target != 0 {
                    dfa[0][b] = tag(target);
                }
            }
            let mut bfs = VecDeque::new();
            for &child in &root_next {
                if child != 0 {
                    bfs.push_back(child as usize);
                }
            }
            while let Some(u) = bfs.pop_front() {
                let fail_row = dfa[nodes[u].fail as usize];
                let mut row = fail_row;
                for &(byte, target) in &nodes[u].edges {
                    row[byte as usize] = tag(target);
                    bfs.push_back(target as usize);
                }
                dfa[u] = row;
            }
            dfa
        } else {
            Vec::new()
        };

        Some(Self {
            root_next,
            dfa,
            nodes,
            pattern_lens,
        })
    }

    fn replace_into(&self, input: &str, output: &mut String, scratch: &mut MatcherScratch) {
        let bytes = input.as_bytes();
        scratch.matches.clear();
        scratch.fast_intervals.clear();
        let mut already_sorted = true;
        let mut prev_key = (0usize, 0usize);
        let mut state = 0usize;
        let mut idx = 0usize;

        if !self.dfa.is_empty() {
            while idx < bytes.len() {
                let entry = self.dfa[state][bytes[idx] as usize];
                idx += 1;
                state = (entry & DFA_STATE_MASK) as usize;
                if (entry & DFA_OUTPUT_BIT) == 0 {
                    continue;
                }
                let node = &self.nodes[state];
                if let Some(rank) = node.output {
                    let start = idx - self.pattern_lens[rank];
                    let key = (rank, start);
                    if key < prev_key {
                        already_sorted = false;
                    }
                    prev_key = key;
                    scratch.matches.push((rank, start, idx));
                }
                let mut df = node.dict_fail as usize;
                while df != 0 {
                    let df_node = &self.nodes[df];
                    if let Some(rank) = df_node.output {
                        let start = idx - self.pattern_lens[rank];
                        let key = (rank, start);
                        if key < prev_key {
                            already_sorted = false;
                        }
                        prev_key = key;
                        scratch.matches.push((rank, start, idx));
                    }
                    df = df_node.dict_fail as usize;
                }
            }
        } else {
            while idx < bytes.len() {
                let byte = bytes[idx];
                idx += 1;
                if state == 0 {
                    state = self.root_next[byte as usize] as usize;
                    if state == 0 {
                        continue;
                    }
                } else {
                    state = loop {
                        if let Some(target) = find_edge(&self.nodes[state].edges, byte) {
                            break target as usize;
                        }
                        let f = self.nodes[state].fail as usize;
                        if f == 0 {
                            break self.root_next[byte as usize] as usize;
                        }
                        state = f;
                    };
                    if state == 0 {
                        continue;
                    }
                }
                let node = &self.nodes[state];
                if let Some(rank) = node.output {
                    let start = idx - self.pattern_lens[rank];
                    let key = (rank, start);
                    if key < prev_key {
                        already_sorted = false;
                    }
                    prev_key = key;
                    scratch.matches.push((rank, start, idx));
                }
                let mut df = node.dict_fail as usize;
                while df != 0 {
                    let df_node = &self.nodes[df];
                    if let Some(rank) = df_node.output {
                        let start = idx - self.pattern_lens[rank];
                        let key = (rank, start);
                        if key < prev_key {
                            already_sorted = false;
                        }
                        prev_key = key;
                        scratch.matches.push((rank, start, idx));
                    }
                    df = df_node.dict_fail as usize;
                }
            }
        }

        if scratch.matches.is_empty() {
            output.push_str(input);
            return;
        }
        if scratch.matches.len() == 1 {
            let (_, start, end) = scratch.matches[0];
            output.push_str(&input[..start]);
            output.push_str(REDACTED);
            output.push_str(&input[end..]);
            return;
        }

        if !already_sorted {
            scratch
                .matches
                .sort_unstable_by_key(|&(rank, start, _)| (rank, start));
        }

        let mut tree_intervals: Option<BTreeMap<usize, usize>> = None;
        let mut max_accepted_end = 0usize;
        let mut prev_rank = usize::MAX;
        let mut prev_rank_last_end = 0usize;

        for &(rank, start, end) in &scratch.matches {
            if rank != prev_rank {
                prev_rank = rank;
                prev_rank_last_end = 0;
            } else if start < prev_rank_last_end {
                continue;
            }

            if let Some(tree) = tree_intervals.as_mut() {
                if start >= max_accepted_end {
                    tree.insert(start, end);
                    max_accepted_end = end;
                    prev_rank_last_end = end;
                    continue;
                }
                let overlaps_prev = tree
                    .range(..=start)
                    .next_back()
                    .is_some_and(|(_, &prev_end)| prev_end > start);
                if overlaps_prev {
                    continue;
                }
                let overlaps_next = tree
                    .range(start..)
                    .next()
                    .is_some_and(|(&next_start, _)| next_start < end);
                if overlaps_next {
                    continue;
                }
                tree.insert(start, end);
                prev_rank_last_end = end;
            } else if start >= max_accepted_end {
                scratch.fast_intervals.push((start, end));
                max_accepted_end = end;
                prev_rank_last_end = end;
            } else {
                let mut tree: BTreeMap<usize, usize> = scratch.fast_intervals.drain(..).collect();
                let overlaps_prev = tree
                    .range(..=start)
                    .next_back()
                    .is_some_and(|(_, &prev_end)| prev_end > start);
                let overlaps_next = !overlaps_prev
                    && tree
                        .range(start..)
                        .next()
                        .is_some_and(|(&next_start, _)| next_start < end);
                if !overlaps_prev && !overlaps_next {
                    tree.insert(start, end);
                    prev_rank_last_end = end;
                }
                tree_intervals = Some(tree);
            }
        }

        let mut cursor = 0usize;
        if let Some(tree) = tree_intervals {
            for (start, end) in tree {
                output.push_str(&input[cursor..start]);
                output.push_str(REDACTED);
                cursor = end;
            }
        } else {
            for &(start, end) in &scratch.fast_intervals {
                output.push_str(&input[cursor..start]);
                output.push_str(REDACTED);
                cursor = end;
            }
        }
        output.push_str(&input[cursor..]);
    }
}

#[inline]
fn find_edge(edges: &[(u8, u32)], byte: u8) -> Option<u32> {
    if edges.len() <= 8 {
        for &(edge_byte, target) in edges {
            if edge_byte == byte {
                return Some(target);
            }
            if edge_byte > byte {
                break;
            }
        }
        None
    } else {
        edges
            .binary_search_by_key(&byte, |(edge_byte, _)| *edge_byte)
            .ok()
            .map(|idx| edges[idx].1)
    }
}

const ALPHA_TABLE: [bool; 256] = {
    let mut table = [false; 256];
    let mut i = b'A' as usize;
    while i <= b'Z' as usize {
        table[i] = true;
        i += 1;
    }
    i = b'a' as usize;
    while i <= b'z' as usize {
        table[i] = true;
        i += 1;
    }
    table
};

const IDENT_TABLE: [bool; 256] = {
    let mut table = ALPHA_TABLE;
    let mut i = b'0' as usize;
    while i <= b'9' as usize {
        table[i] = true;
        i += 1;
    }
    table[b'_' as usize] = true;
    table[b'-' as usize] = true;
    table[b'%' as usize] = true;
    table
};

const SEP_QUOTE_TABLE: [bool; 256] = {
    let mut table = [false; 256];
    table[b' ' as usize] = true;
    table[b'\t' as usize] = true;
    table[b'"' as usize] = true;
    table[b'\'' as usize] = true;
    table
};

const VALUE_STOP_TABLE: [bool; 256] = {
    let mut table = [false; 256];
    table[b'&' as usize] = true;
    table[b';' as usize] = true;
    table[b'\r' as usize] = true;
    table[b'\n' as usize] = true;
    table[b'"' as usize] = true;
    table[b'\'' as usize] = true;
    table[b'<' as usize] = true;
    table[b'>' as usize] = true;
    table[b'}' as usize] = true;
    table
};

const AUTH_STOP_TABLE: [bool; 256] = {
    let mut table = VALUE_STOP_TABLE;
    table[b' ' as usize] = true;
    table[b'\t' as usize] = true;
    table[b',' as usize] = true;
    table[b']' as usize] = true;
    table[b')' as usize] = true;
    table
};

fn push_merged_span(merged: &mut Vec<(usize, usize)>, start: usize, end: usize) {
    if let Some(last) = merged.last_mut() {
        if start <= last.1 {
            last.1 = last.1.max(end);
            return;
        }
    }
    merged.push((start, end));
}

fn collect_redaction_spans(input: &str) -> Vec<(usize, usize)> {
    let mut url_spans = Vec::new();
    for (start, _) in input.match_indices("://") {
        let authority = start + 3;
        let end = input[authority..]
            .find(['/', '?', '#', ' ', '\n', '"'])
            .map_or(input.len(), |n| authority + n);
        if let Some(at) = input[authority..end].rfind('@') {
            url_spans.push((authority, authority + at));
        }
    }
    let bytes = input.as_bytes();
    // `input[..start].rfind(['?', '&']).is_some_and(|d| input[d..].find([' ', '\n', '\r']).is_none())`
    // holds iff there is a '?' or '&' in `[tail_start, start)`, where `tail_start`
    // is one byte past the last `' ' | '\n' | '\r'` in `input` (or 0 if none).
    let tail_start = input.rfind([' ', '\n', '\r']).map_or(0, |idx| idx + 1);
    let first_query_delimiter = input[tail_start..]
        .find(['?', '&'])
        .map(|rel| tail_start + rel);
    let mut token_spans = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        if ALPHA_TABLE[bytes[pos] as usize] {
            let start = pos;
            pos += 1;
            while pos < bytes.len() && IDENT_TABLE[bytes[pos] as usize] {
                pos += 1;
            }
            let mut key = &input[start..pos];
            if pos - start == 3 && key.eq_ignore_ascii_case("api") {
                let mut after_api = pos;
                while after_api < bytes.len() && bytes[after_api].is_ascii_whitespace() {
                    after_api += 1;
                }
                if input[after_api..]
                    .get(..3)
                    .is_some_and(|next| next.eq_ignore_ascii_case("key"))
                {
                    key = "api_key";
                    pos = after_api + 3;
                }
            }
            let key_len = pos - start;
            if key_len > 3
                && (bytes[start] == b's' || bytes[start] == b'r')
                && bytes[start + 1] == b'k'
                && bytes[start + 2] == b'-'
            {
                token_spans.push((start, pos));
            }
            let mut sep = pos;
            while sep < bytes.len() && SEP_QUOTE_TABLE[bytes[sep] as usize] {
                sep += 1;
            }
            if sep < bytes.len()
                && (bytes[sep] == b'=' || bytes[sep] == b':')
                && (is_credential_field(key)
                    || (matches!(first_query_delimiter, Some(delimiter) if delimiter < start)
                        && is_generic_query_secret(key)))
            {
                let mut begin = sep + 1;
                while begin < bytes.len() && SEP_QUOTE_TABLE[bytes[begin] as usize] {
                    begin += 1;
                }
                let mut end = begin;
                while end < bytes.len() && !VALUE_STOP_TABLE[bytes[end] as usize] {
                    end += 1;
                }
                // Query values end at whitespace; header diagnostics may
                // contain an auth scheme followed by a token.
                if let Some(n) = input[begin..end].find([' ', '\t']) {
                    let first = &input[begin..begin + n];
                    if !first.eq_ignore_ascii_case("bearer") && !first.eq_ignore_ascii_case("basic")
                    {
                        end = begin + n;
                    }
                }
                if begin < end {
                    token_spans.push((begin, end));
                }
            }
            if (key_len == 6 && key.eq_ignore_ascii_case("bearer"))
                || (key_len == 5 && key.eq_ignore_ascii_case("basic"))
            {
                let mut begin = pos;
                while begin < bytes.len() && bytes[begin].is_ascii_whitespace() {
                    begin += 1;
                }
                let mut end = begin;
                while end < bytes.len() && !AUTH_STOP_TABLE[bytes[end] as usize] {
                    end += 1;
                }
                if begin > pos && end > begin {
                    token_spans.push((begin, end));
                }
            }
        } else {
            pos += 1;
        }
    }
    debug_assert!(token_spans.windows(2).all(|w| w[0] <= w[1]));
    if url_spans.is_empty() {
        let mut merged = Vec::with_capacity(token_spans.len());
        for (start, end) in token_spans {
            push_merged_span(&mut merged, start, end);
        }
        return merged;
    }
    if token_spans.is_empty() {
        let mut merged = Vec::with_capacity(url_spans.len());
        for (start, end) in url_spans {
            push_merged_span(&mut merged, start, end);
        }
        return merged;
    }
    // Both url_spans and token_spans are already sorted by `start`.
    let mut merged = Vec::with_capacity(url_spans.len() + token_spans.len());
    let mut ui = 0usize;
    let mut ti = 0usize;
    while ui < url_spans.len() && ti < token_spans.len() {
        if url_spans[ui] <= token_spans[ti] {
            let (s, e) = url_spans[ui];
            push_merged_span(&mut merged, s, e);
            ui += 1;
        } else {
            let (s, e) = token_spans[ti];
            push_merged_span(&mut merged, s, e);
            ti += 1;
        }
    }
    while ui < url_spans.len() {
        let (s, e) = url_spans[ui];
        push_merged_span(&mut merged, s, e);
        ui += 1;
    }
    while ti < token_spans.len() {
        let (s, e) = token_spans[ti];
        push_merged_span(&mut merged, s, e);
        ti += 1;
    }
    merged
}

#[derive(Default)]
pub struct FlightRecordSanitizer {
    secrets: HashSet<String>,
    matcher: Option<SecretMatcher>,
}

impl FlightRecordSanitizer {
    fn insert_secret(&mut self, secret: &str) {
        if !secret.is_empty() && !self.secrets.contains(secret) {
            self.secrets.insert(secret.to_string());
            self.matcher = None;
        }
    }

    fn ensure_matcher(&mut self) {
        if self.matcher.is_none() && !self.secrets.is_empty() {
            self.matcher = SecretMatcher::from_secrets(&self.secrets);
        }
    }

    pub fn discover_text(&mut self, input: &str) {
        for (start, end) in collect_redaction_spans(input) {
            self.insert_secret(&input[start..end]);
        }
    }

    pub fn discover(&mut self, value: &Value) {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if is_credential_field(key) {
                        self.collect(value);
                    } else {
                        self.discover(value);
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.discover(value);
                }
            }
            Value::String(text) => {
                self.discover_text(text);
            }
            _ => {}
        }
    }

    fn collect(&mut self, value: &Value) {
        match value {
            Value::String(s) if !s.is_empty() => {
                self.insert_secret(s);
                if let Some((scheme, token)) = s.split_once(' ') {
                    if scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic")
                    {
                        self.insert_secret(token);
                    }
                }
                for part in s.split(';') {
                    if let Some((_, token)) = part.trim().split_once('=') {
                        if !token.is_empty() {
                            self.insert_secret(token);
                        }
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.collect(value);
                }
            }
            Value::Object(values) => {
                for value in values.values() {
                    self.collect(value);
                }
            }
            _ => {}
        }
    }

    pub fn sanitize_value(&mut self, value: &mut Value) {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if is_credential_field(key) {
                        *value = Value::String(REDACTED.into());
                    } else {
                        self.sanitize_value(value);
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.sanitize_value(value);
                }
            }
            Value::String(text) => *text = self.clean_text(text),
            _ => {}
        }
    }

    /// Recognizes URL userinfo/query credentials and labelled credentials in
    /// diagnostics, plus unlabelled auth schemes and API tokens. Known
    /// credentials are replaced even when echoed unlabelled.
    pub fn clean_text(&mut self, input: &str) -> String {
        let merged = collect_redaction_spans(input);
        for &(start, end) in &merged {
            self.insert_secret(&input[start..end]);
        }
        if merged.is_empty() && self.secrets.is_empty() {
            return input.to_string();
        }
        self.ensure_matcher();
        let mut output = String::with_capacity(input.len());
        let mut scratch = MatcherScratch::default();
        let mut cursor = 0usize;
        for &(start, end) in &merged {
            if cursor < start {
                match self.matcher.as_ref() {
                    Some(matcher) => {
                        matcher.replace_into(&input[cursor..start], &mut output, &mut scratch)
                    }
                    None => output.push_str(&input[cursor..start]),
                }
            }
            output.push_str(REDACTED);
            cursor = end;
        }
        if cursor < input.len() {
            match self.matcher.as_ref() {
                Some(matcher) => matcher.replace_into(&input[cursor..], &mut output, &mut scratch),
                None => output.push_str(&input[cursor..]),
            }
        }
        output
    }

    pub fn json(&mut self, bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
        let mut value: Value =
            serde_json::from_slice(bytes).map_err(|_| "artifact is not valid JSON")?;
        self.discover(&value);
        self.sanitize_value(&mut value);
        serde_json::to_vec_pretty(&value).map_err(|_| "artifact serialization failed")
    }

    /// Recognizes provider SSE frames and replaces only the bytes of a JSON
    /// data payload. Every other byte of the recorded frame - field names,
    /// prefixes, `data: [DONE]`, line endings and delimiters - is copied
    /// verbatim, so this artifact stays a reader of the wire and never a
    /// second producer of SSE frame syntax.
    pub fn sse(&mut self, bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
        let text = std::str::from_utf8(bytes).map_err(|_| "artifact is not UTF-8")?;
        let mut output = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(position) = rest.find('\n') {
            // Keep each line's own terminator: `\r\n` stays `\r\n`.
            let line = rest[..position]
                .strip_suffix('\r')
                .unwrap_or(&rest[..position]);
            output.push_str(&self.sse_line(line)?);
            output.push_str(&rest[line.len()..=position]);
            rest = &rest[position + 1..];
        }
        if !rest.is_empty() {
            output.push_str(&self.sse_line(rest)?);
        }
        Ok(output.into_bytes())
    }

    /// Only the JSON payload of a non-terminal `data:` line is re-serialized.
    fn sse_line(&mut self, line: &str) -> Result<String, &'static str> {
        let Some(data) = line.strip_prefix("data:") else {
            // Frame syntax (`:`, `event:`, `id:`, `retry:` and their
            // delimiters) is copied through verbatim; only value bodies may be
            // scrubbed, so a learned secret can never rewrite a field name.
            if line.is_empty() {
                return Ok(String::new());
            }
            if let Some(comment) = line.strip_prefix(':') {
                return Ok(format!(":{}", self.clean_text(comment)));
            }
            for prefix in ["event:", "id:", "retry:"] {
                if let Some(value) = line.strip_prefix(prefix) {
                    return Ok(format!("{prefix}{}", self.clean_text(value)));
                }
            }
            return Err("unrecognized SSE artifact");
        };
        let payload = data.trim();
        if payload == "[DONE]" {
            return Ok(line.to_owned());
        }
        let mut value: Value =
            serde_json::from_str(payload).map_err(|_| "artifact is not valid JSON")?;
        self.discover(&value);
        self.sanitize_value(&mut value);
        let sanitized = serde_json::to_vec(&value).map_err(|_| "artifact serialization failed")?;
        let head = &line[..line.len() - data.len()];
        let lead = &data[..data.len() - data.trim_start().len()];
        let trail = &data[data.trim_end().len()..];
        let sanitized = std::str::from_utf8(&sanitized).map_err(|_| "artifact is not UTF-8")?;
        let mut output = String::with_capacity(line.len() + sanitized.len());
        output.push_str(head);
        output.push_str(lead);
        output.push_str(sanitized);
        output.push_str(trail);
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_fields_include_auth_aliases_but_preserve_business_fields() {
        for field in [
            "x-auth-token",
            "x-client-secret",
            "auth_token",
            "client_secret",
            "secret",
            "key",
            "customToken",
            "custom_secret",
            "custom-key",
        ] {
            assert!(is_credential_field(field), "{field}");
        }
        for field in [
            "max_tokens",
            "completion_tokens",
            "prompt_tokens",
            "input_tokens",
            "output_tokens",
            "total_tokens",
            "tool_call_id",
            "key_alias",
        ] {
            assert!(!is_credential_field(field), "{field}");
        }
    }

    #[test]
    fn credential_table_entries_match_legacy_classification() {
        for field in CREDENTIAL_FIELD_EXACT {
            assert!(
                is_credential_field(field.0),
                "exact table entry {}",
                field.0
            );
            assert!(
                legacy_is_credential_field(field.0),
                "exact table entry {} legacy",
                field.0
            );
        }
        for field in CREDENTIAL_FIELD_EXCLUDED {
            assert!(
                !is_credential_field(field.0),
                "excluded table entry {}",
                field.0
            );
            assert!(
                !legacy_is_credential_field(field.0),
                "excluded table entry {} legacy",
                field.0
            );
        }
        for secret in GENERIC_QUERY_SECRETS {
            assert!(
                is_generic_query_secret(secret.0),
                "generic query secret {}",
                secret.0
            );
        }
    }

    #[test]
    fn clean_text_scrubs_unlabelled_credentials() {
        let mut sanitizer = FlightRecordSanitizer::default();
        assert_eq!(
            sanitizer.clean_text(
                "é Bearer bearer-value, Basic\tYmFzaWM=; (sk-private_123) rk-private-456"
            ),
            "é Bearer [REDACTED], Basic\t[REDACTED]; ([REDACTED]) [REDACTED]"
        );
        assert_eq!(sanitizer.clean_text("echo bearer-value"), "echo [REDACTED]");
    }

    #[test]
    fn json_redacts_key_and_preserves_key_alias_and_usage() {
        let mut sanitizer = FlightRecordSanitizer::default();
        let result = sanitizer
            .json(br#"{"key":"private-value","key_alias":"public-alias","max_tokens":42}"#)
            .unwrap();
        let value: Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(value["key"], REDACTED);
        assert_eq!(value["key_alias"], "public-alias");
        assert_eq!(value["max_tokens"], 42);
    }

    #[test]
    fn sse_preserves_recorded_frame_syntax_and_redacts_only_payload() {
        let mut sanitizer = FlightRecordSanitizer::default();
        let input = "event: response.output_text.delta\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\",\"api_key\":\"sk-frame-secret\"}\r\n\r\ndata: [DONE]\r\n\r\n";
        let output = String::from_utf8(sanitizer.sse(input.as_bytes()).unwrap()).unwrap();

        // Frame structure, field names, `[DONE]` and line endings are recorded
        // bytes: they must survive byte-exactly, including CRLF and the blank
        // line that terminates each frame. Only the JSON payload is replaced.
        let payload =
            "{\"api_key\":\"[REDACTED]\",\"delta\":\"hi\",\"type\":\"response.output_text.delta\"}";
        assert_eq!(
            output,
            format!(
                "event: response.output_text.delta\r\ndata: {payload}\r\n\r\ndata: [DONE]\r\n\r\n"
            )
        );
        assert!(!output.contains("sk-frame-secret"), "{output}");
    }

    #[test]
    fn sse_keeps_compact_payload_and_crlf_free_frames_byte_exact() {
        let mut sanitizer = FlightRecordSanitizer::default();
        let input = b"data: {\"type\":\"response.completed\",\"headers\":{\"authorization\":\"Bearer leaked-token\"}}\n\ndata: [DONE]\n\n";
        let output = String::from_utf8(sanitizer.sse(input).unwrap()).unwrap();
        assert_eq!(
            output,
            "data: {\"headers\":{\"authorization\":\"[REDACTED]\"},\"type\":\"response.completed\"}\n\ndata: [DONE]\n\n"
        );
        assert!(!output.contains("leaked-token"), "{output}");
    }

    /// A secret learned from an earlier artifact must never let the sanitizer
    /// rewrite SSE frame syntax. Field names, their `:` delimiters and the
    /// comment marker are recorded bytes: only value bodies may be scrubbed.
    #[test]
    fn sse_never_rewrites_field_names_learned_as_secrets() {
        let mut sanitizer = FlightRecordSanitizer::default();
        // A credential field whose *value* reads like an SSE field name. The
        // sanitizer records "event" as a known secret, so passing the whole
        // structural line through clean_text would rewrite the field name.
        let first = br#"data: {"api_key":"event"}"#;
        let _ = sanitizer.sse(first).unwrap();

        let output = String::from_utf8(sanitizer.sse(b"event: delta\n\n").unwrap()).unwrap();

        assert!(output.starts_with("event: "), "{output}");
        assert!(!output.contains("[REDACTED]:"), "{output}");
    }

    fn legacy_is_credential_field(name: &str) -> bool {
        let normalized = name.to_ascii_lowercase().replace('-', "_");
        let compact: String = normalized
            .chars()
            .filter(|character| character.is_ascii_alphanumeric())
            .collect();
        matches!(
            compact.as_str(),
            "authorization"
                | "proxyauthorization"
                | "cookie"
                | "setcookie"
                | "apikey"
                | "xapikey"
                | "accesstoken"
                | "refreshtoken"
                | "idtoken"
                | "token"
                | "clientsecret"
                | "password"
                | "credential"
                | "credentials"
                | "authentication"
                | "authenticationdiagnostics"
        ) || (compact != "keyalias"
            && (compact.ends_with("token")
                || compact.ends_with("secret")
                || compact.ends_with("key")))
    }

    #[derive(Default)]
    struct ReferenceSanitizer {
        secrets: std::collections::BTreeSet<String>,
    }

    impl ReferenceSanitizer {
        fn clean_text(&mut self, input: &str) -> String {
            let mut output = input.to_string();
            let mut spans = Vec::new();
            for (start, _) in input.match_indices("://") {
                let authority = start + 3;
                let end = input[authority..]
                    .find(['/', '?', '#', ' ', '\n', '"'])
                    .map_or(input.len(), |n| authority + n);
                if let Some(at) = input[authority..end].rfind('@') {
                    spans.push((authority, authority + at));
                }
            }
            let bytes = input.as_bytes();
            let mut pos = 0;
            while pos < bytes.len() {
                if bytes[pos].is_ascii_alphabetic() {
                    let start = pos;
                    while pos < bytes.len()
                        && (bytes[pos].is_ascii_alphanumeric() || b"_-%".contains(&bytes[pos]))
                    {
                        pos += 1;
                    }
                    let mut key = &input[start..pos];
                    if key.eq_ignore_ascii_case("api") {
                        let mut after_api = pos;
                        while after_api < bytes.len() && bytes[after_api].is_ascii_whitespace() {
                            after_api += 1;
                        }
                        if input[after_api..]
                            .get(..3)
                            .is_some_and(|next| next.eq_ignore_ascii_case("key"))
                        {
                            key = "api_key";
                            pos = after_api + 3;
                        }
                    }
                    let mut sep = pos;
                    while sep < bytes.len() && b" \t\"'".contains(&bytes[sep]) {
                        sep += 1;
                    }
                    let query_parameter =
                        input[..start].rfind(['?', '&']).is_some_and(|delimiter| {
                            input[delimiter..].find([' ', '\n', '\r']).is_none()
                        });
                    let generic_query_secret = query_parameter
                        && matches!(
                            key.to_ascii_lowercase().as_str(),
                            "key"
                                | "secret"
                                | "signature"
                                | "sig"
                                | "x-amz-credential"
                                | "x-amz-signature"
                        );
                    if (legacy_is_credential_field(key) || generic_query_secret)
                        && sep < bytes.len()
                        && b"=:".contains(&bytes[sep])
                    {
                        let mut begin = sep + 1;
                        while begin < bytes.len() && b" \t\"'".contains(&bytes[begin]) {
                            begin += 1;
                        }
                        let mut end = begin;
                        while end < bytes.len() && !b"&;\r\n\"'<>}".contains(&bytes[end]) {
                            end += 1;
                        }
                        if let Some(n) = input[begin..end].find([' ', '\t']) {
                            let first = &input[begin..begin + n];
                            if !first.eq_ignore_ascii_case("bearer")
                                && !first.eq_ignore_ascii_case("basic")
                            {
                                end = begin + n;
                            }
                        }
                        if begin < end {
                            spans.push((begin, end));
                        }
                    }
                    if key.eq_ignore_ascii_case("bearer") || key.eq_ignore_ascii_case("basic") {
                        let mut begin = pos;
                        while begin < bytes.len() && bytes[begin].is_ascii_whitespace() {
                            begin += 1;
                        }
                        let mut end = begin;
                        while end < bytes.len() && !b" \t\r\n\"',;<>}])".contains(&bytes[end]) {
                            end += 1;
                        }
                        if begin > pos && end > begin {
                            spans.push((begin, end));
                        }
                    }
                    if (key.starts_with("sk-") || key.starts_with("rk-")) && key.len() > 3 {
                        spans.push((start, pos));
                    }
                } else {
                    pos += 1;
                }
            }
            spans.sort_unstable();
            let mut merged: Vec<(usize, usize)> = Vec::new();
            for (start, end) in spans {
                if let Some(last) = merged.last_mut() {
                    if start <= last.1 {
                        last.1 = last.1.max(end);
                        continue;
                    }
                }
                merged.push((start, end));
            }
            for (start, end) in merged.into_iter().rev() {
                self.secrets.insert(input[start..end].to_string());
                output.replace_range(start..end, REDACTED);
            }
            let mut secrets: Vec<_> = self.secrets.iter().collect();
            secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
            for secret in secrets {
                output = output.replace(secret, REDACTED);
            }
            output
        }
    }

    #[test]
    fn redaction_parity_across_url_query_credentials_overlapping_json_and_sse() {
        for field in [
            "key",
            "key_alias",
            "KEY-ALIAS",
            "custom_token",
            "very_long_custom_enterprise_auth_secret",
            "max_tokens",
            "authenticationdiagnostics",
            "x-api-key",
            "",
            "---",
            "a_very_long_non_secret_business_field_name_exceeding_32_bytes",
        ] {
            assert_eq!(
                is_credential_field(field),
                legacy_is_credential_field(field),
                "field={field}"
            );
        }

        let mut fast = FlightRecordSanitizer::default();
        let mut legacy = ReferenceSanitizer::default();

        // Overlapping secrets (longest-first + tie-breaks + self-overlap).
        for secret in [
            "WXYZA",
            "YZAB",
            "B",
            "secret-longer",
            "secret",
            "ABA",
            "XY",
            "YZ",
        ] {
            fast.insert_secret(secret);
            legacy.secrets.insert(secret.to_string());
        }

        let samples = [
            // URL userinfo
            "https://alice:hunter2@api.example.test:8443/v1/responses?ok=1",
            "http://bob:p@ss@host/path",
            // Query params without trailing whitespace (generic query secrets trigger)
            "https://example.test/v1?key=qkey1&secret=qsec1&signature=qsig1&sig=qs1&x-amz-credential=amzcred&x-amz-signature=amzsig&ok=yes",
            // Query params WITH trailing whitespace (generic query secrets do NOT trigger)
            "https://example.test/v1?key=qkey2&secret=qsec2&ok=yes trailing-text",
            "https://example.test/v1?key=qkey3\nnext-line",
            "https://example.test/v1?key=qkey4\rnext-cr",
            // Query params after whitespace/newline
            "request failed for https://example.test/v1?key=qkey5&sig=qsig5",
            "first line\nhttps://example.test/v1?secret=qsec5&ok=1",
            // Labelled credentials
            "api_key=ak_val1 api key: ak_val2 X-API-Key: \"quoted_ak\" authorization='Bearer auth_tok_1' Proxy-Authorization: Basic cHJveHk6MQ==",
            // Bearer / Basic / sk- / rk-
            "é Bearer bearer_tok_99, Basic\tYmFzaWMtOTk=; (sk-live_12345) rk-live-67890 sk-",
            // sk-/rk- identifiers that are ALSO credential fields or query params
            "sk-token=secret_val",
            "rk-key=rk_secret",
            "https://u:p@h/x?sk-key=val",
            "https://u:p@h/x?rk-secret=val2",
            "sk-token: Bearer bearer_inner",
            // Unlabelled echoed secrets & overlapping secrets
            "echo qkey1 and auth_tok_1 and sk-live_12345",
            "overlap WXYZAB and secret-longer vs secret and ABABA and XYZ",
        ];

        for sample in samples {
            assert_eq!(
                fast.clean_text(sample),
                legacy.clean_text(sample),
                "parity mismatch for: {sample}"
            );
        }
        assert_eq!(
            fast.clean_text("sk-token=secret_val"),
            "[REDACTED]=[REDACTED]"
        );
        assert_eq!(
            fast.clean_text("https://u:p@h/x?sk-key=val"),
            "https://[REDACTED]@h/x?[REDACTED]=[REDACTED]"
        );

        // JSON & SSE parity
        let mut discovery = FlightRecordSanitizer::default();
        let json_payload = br#"{"Authorization":"Bearer json_secret","Cookie":"sid=cookie_val; theme=dark","key":"top_secret","key_alias":"keep_alias","url":"https://u:p@h/x?signature=sig_val","echo":"echo json_secret cookie_val sig_val u:p","max_tokens":128}"#;
        let sanitized_json = discovery.json(json_payload).unwrap();
        let json_val: Value = serde_json::from_slice(&sanitized_json).unwrap();
        assert_eq!(json_val["Authorization"], REDACTED);
        assert_eq!(json_val["Cookie"], REDACTED);
        assert_eq!(json_val["key"], REDACTED);
        assert_eq!(json_val["key_alias"], "keep_alias");
        assert_eq!(json_val["max_tokens"], 128);
        assert_eq!(
            json_val["url"],
            "https://[REDACTED]@h/x?signature=[REDACTED]"
        );
        assert_eq!(
            json_val["echo"],
            "echo [REDACTED] [REDACTED] [REDACTED] [REDACTED]"
        );

        let sse_payload = concat!(
            ": comment Bearer comment_tok\n",
            "event: custom_ev\n",
            "id: req_1\n",
            "retry: 1000\n",
            "data: {\"delta\":\"echo comment_tok\",\"api_key\":\"sk-sse-secret\"}\r\n",
            "\r\n",
            "data: {\"delta\":\"echo sk-sse-secret\"}\n\n",
            "data: [DONE]\n\n"
        );
        let sanitized_sse =
            String::from_utf8(discovery.sse(sse_payload.as_bytes()).unwrap()).unwrap();
        assert!(!sanitized_sse.contains("comment_tok"), "{sanitized_sse}");
        assert!(!sanitized_sse.contains("sk-sse-secret"), "{sanitized_sse}");
        assert!(
            sanitized_sse.contains("data: [DONE]\n\n"),
            "{sanitized_sse}"
        );
        assert!(sanitized_sse.contains("\r\n\r\n"), "{sanitized_sse}");
    }

    #[test]
    fn discover_text_learns_secrets_without_double_cleaning() {
        let mut sanitizer = FlightRecordSanitizer::default();
        sanitizer.discover_text(
            "url=https://u1:p1@example.test?key=qsecret1&ok=1 Bearer btok1 sk-disc_123",
        );
        let cleaned = sanitizer.clean_text("echo u1:p1 qsecret1 btok1 sk-disc_123");
        assert_eq!(cleaned, "echo [REDACTED] [REDACTED] [REDACTED] [REDACTED]");
    }

    #[test]
    fn clean_text_multi_mb_payload_with_many_tokens_and_query_delimiters_is_fast() {
        let mut sanitizer = FlightRecordSanitizer::default();
        for idx in 0..40 {
            sanitizer.insert_secret(&format!("echoed-secret-token-{idx:02}-abcdefghijkl"));
        }

        // Compare 256 KiB vs 2.5 MiB (10x) to verify near-linear scaling and
        // stay well under a 1s unoptimized debug-build ceiling on CI runners.
        let unit = "https://user:pass@example.test/v1?a=1&b=2&c=3&key=val_trailing Bearer tok_abc123 rk-unit_999 echoed-secret-token-07-abcdefghijkl ?&?&?&?& padding_payload_content_block ";
        let build_payload = |target_bytes: usize| {
            let repeat_count = target_bytes / unit.len();
            let mut buf = String::with_capacity(repeat_count * unit.len() + 64);
            for _ in 0..repeat_count {
                buf.push_str(unit);
            }
            buf.push_str("https://final:pw@example.test/v1?x=1&key=final_query_secret");
            buf
        };

        let small_payload = build_payload(256 * 1024);
        let small_started = std::time::Instant::now();
        sanitizer.discover_text(&small_payload);
        let _ = sanitizer.clean_text(&small_payload);
        let small_elapsed = small_started.elapsed();

        let payload = build_payload(2560 * 1024);
        assert!(payload.len() >= 2 * 1024 * 1024);

        let started = std::time::Instant::now();
        sanitizer.discover_text(&payload);
        let cleaned = sanitizer.clean_text(&payload);
        let elapsed = started.elapsed();

        assert!(
            elapsed < std::time::Duration::from_millis(1000),
            "multi-MB discover+clean took {:?} (expected < 1000ms)",
            elapsed
        );
        let linear_ceiling = small_elapsed
            .saturating_mul(30)
            .max(std::time::Duration::from_millis(300));
        assert!(
            elapsed <= linear_ceiling,
            "multi-MB discover+clean ({:?}) scaled superlinearly vs 256 KiB ({:?}, ceiling {:?})",
            elapsed,
            small_elapsed,
            linear_ceiling
        );
        assert!(!cleaned.contains("user:pass"));
        assert!(!cleaned.contains("tok_abc123"));
        assert!(!cleaned.contains("rk-unit_999"));
        assert!(!cleaned.contains("echoed-secret-token-07-abcdefghijkl"));
        assert!(!cleaned.contains("final:pw"));
        assert!(!cleaned.contains("final_query_secret"));
    }
}
