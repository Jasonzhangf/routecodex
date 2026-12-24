// feature_id: v3.virtual_router_full_function
use serde_json::Value;
use std::io::Write;

#[derive(Default)]
struct ByteCount {
    ascii: usize,
    non_ascii: usize,
}

impl ByteCount {
    fn add_text(&mut self, text: &str) {
        for byte in text.bytes() {
            if byte.is_ascii() {
                self.ascii += 1;
            } else {
                self.non_ascii += 1;
            }
        }
    }

    fn add_text_excluding_json_media(&mut self, text: &str) {
        let trimmed = trim_rfc8259_ws(text);
        if !(trimmed.starts_with('[') || trimmed.starts_with('{'))
            || !is_valid_json_container_cursor(trimmed.as_bytes(), false)
        {
            self.add_text(text);
            return;
        }
        self.add_json_excluding_media(text.as_bytes(), false);
    }

    fn add_json_excluding_media(&mut self, bytes: &[u8], escaped: bool) {
        let mut cursor = JsonCursor::new(bytes, escaped);
        let mut expect_inline_data_obj = false;
        let mut inline_data_brace_depth = 0usize;
        let mut expect_file_data_obj = false;
        let mut file_data_brace_depth = 0usize;
        let mut expect_media_data_value = false;
        let mut expect_media_url_obj = false;
        let mut media_url_brace_depth = 0usize;
        while let Some((b, tok_start, tok_end)) = cursor.next_raw_step() {
            if b != b'"' {
                if b == b'{' {
                    if expect_inline_data_obj && inline_data_brace_depth == 0 {
                        inline_data_brace_depth = 1;
                        expect_inline_data_obj = false;
                    } else if inline_data_brace_depth > 0 {
                        inline_data_brace_depth += 1;
                    }
                    if expect_file_data_obj && file_data_brace_depth == 0 {
                        file_data_brace_depth = 1;
                        expect_file_data_obj = false;
                    } else if file_data_brace_depth > 0 {
                        file_data_brace_depth += 1;
                    }
                    if expect_media_url_obj && media_url_brace_depth == 0 {
                        media_url_brace_depth = 1;
                        expect_media_url_obj = false;
                    } else if media_url_brace_depth > 0 {
                        media_url_brace_depth += 1;
                    }
                } else if b == b'}' {
                    if inline_data_brace_depth > 0 {
                        inline_data_brace_depth -= 1;
                    }
                    if file_data_brace_depth > 0 {
                        file_data_brace_depth -= 1;
                    }
                    if media_url_brace_depth > 0 {
                        media_url_brace_depth -= 1;
                    }
                } else if !is_rfc8259_ws(b) && b != b':' {
                    expect_inline_data_obj = false;
                    expect_file_data_obj = false;
                    expect_media_data_value = false;
                    expect_media_url_obj = false;
                }
                for &raw in &bytes[tok_start..tok_end] {
                    self.add_byte(raw);
                }
                continue;
            }
            let str_start = tok_start;
            let content_start = tok_end;
            let content_end = cursor.skip_to_closing_quote();
            let str_end = cursor.pos();
            let content = &bytes[content_start..content_end];

            let mut lookahead = cursor.clone();
            let next_non_ws = lookahead.skip_ws_and_peek();
            let is_key = next_non_ws == Some(b':');
            if is_key {
                let mut key_buf = [0u8; 16];
                let key_bytes =
                    decode_json_exact_key_cursor(content, escaped, &mut key_buf).unwrap_or(b"");
                expect_inline_data_obj = key_bytes == b"inlineData" || key_bytes == b"inline_data";
                expect_file_data_obj = key_bytes == b"fileData" || key_bytes == b"file_data";
                expect_media_url_obj = key_bytes == b"image_url"
                    || key_bytes == b"video_url"
                    || key_bytes == b"audio_url";
                expect_media_data_value = (inline_data_brace_depth > 0 && key_bytes == b"data")
                    || (file_data_brace_depth > 0
                        && (key_bytes == b"fileUri" || key_bytes == b"file_uri"))
                    || (media_url_brace_depth > 0 && key_bytes == b"url")
                    || expect_media_url_obj;
                for &raw in &bytes[str_start..str_end] {
                    self.add_byte(raw);
                }
            } else if expect_media_data_value || is_data_media_uri_cursor(content, escaped) {
                expect_media_data_value = false;
                expect_media_url_obj = false;
                // Keep only the enclosing quote token bytes so structure count stays intact.
                self.ascii += if escaped { 4 } else { 2 };
            } else {
                expect_inline_data_obj = false;
                expect_file_data_obj = false;
                expect_media_data_value = false;
                expect_media_url_obj = false;
                if !escaped
                    && starts_with_container_cursor(content, true)
                    && is_valid_json_container_cursor(content, true)
                {
                    self.ascii += 2;
                    self.add_json_excluding_media(content, true);
                } else {
                    for &raw in &bytes[str_start..str_end] {
                        self.add_byte(raw);
                    }
                }
            }
        }
    }

    #[inline]
    fn add_byte(&mut self, byte: u8) {
        if byte.is_ascii() {
            self.ascii += 1;
        } else {
            self.non_ascii += 1;
        }
    }

    fn tokens(&self) -> u64 {
        (self.ascii / 4 + self.non_ascii / 2) as u64
    }
}

#[derive(Clone)]
struct JsonCursor<'a> {
    bytes: &'a [u8],
    idx: usize,
    escaped: bool,
}

impl<'a> JsonCursor<'a> {
    #[inline]
    fn new(bytes: &'a [u8], escaped: bool) -> Self {
        Self {
            bytes,
            idx: 0,
            escaped,
        }
    }

    #[inline]
    fn pos(&self) -> usize {
        self.idx
    }

    #[inline]
    fn peek_logical(&self) -> Option<(u8, usize)> {
        if self.idx >= self.bytes.len() {
            return None;
        }
        let b = self.bytes[self.idx];
        if !self.escaped || b != b'\\' {
            return Some((b, self.idx + 1));
        }
        let next = *self.bytes.get(self.idx + 1)?;
        match next {
            b'"' | b'\\' | b'/' => Some((next, self.idx + 2)),
            b'b' => Some((0x08, self.idx + 2)),
            b'f' => Some((0x0c, self.idx + 2)),
            b'n' => Some((b'\n', self.idx + 2)),
            b'r' => Some((b'\r', self.idx + 2)),
            b't' => Some((b'\t', self.idx + 2)),
            b'u' => {
                if self.idx + 5 >= self.bytes.len() {
                    return None;
                }
                let h0 = decode_hex_nibble(self.bytes[self.idx + 2])?;
                let h1 = decode_hex_nibble(self.bytes[self.idx + 3])?;
                let h2 = decode_hex_nibble(self.bytes[self.idx + 4])?;
                let h3 = decode_hex_nibble(self.bytes[self.idx + 5])?;
                let cp =
                    ((h0 as u16) << 12) | ((h1 as u16) << 8) | ((h2 as u16) << 4) | (h3 as u16);
                let out = if cp <= 0x7f { cp as u8 } else { 0xff };
                Some((out, self.idx + 6))
            }
            _ => None,
        }
    }

    #[inline]
    fn next_raw_step(&mut self) -> Option<(u8, usize, usize)> {
        let start = self.idx;
        if let Some((b, end)) = self.peek_logical() {
            self.idx = end;
            Some((b, start, end))
        } else if start < self.bytes.len() {
            self.idx += 1;
            Some((self.bytes[start], start, self.idx))
        } else {
            None
        }
    }

    #[inline]
    fn skip_ws_and_peek(&mut self) -> Option<u8> {
        while let Some((b, next)) = self.peek_logical() {
            if is_rfc8259_ws(b) {
                self.idx = next;
            } else {
                return Some(b);
            }
        }
        None
    }

    #[inline]
    fn skip_to_closing_quote(&mut self) -> usize {
        while let Some((b, start, end)) = self.next_raw_step() {
            if b == b'\\' {
                let _ = self.next_raw_step();
                continue;
            }
            if b == b'"' {
                return start;
            }
            let _ = end;
        }
        self.bytes.len()
    }
}

#[inline]
fn starts_with_container_cursor(bytes: &[u8], escaped: bool) -> bool {
    let mut cursor = JsonCursor::new(bytes, escaped);
    matches!(cursor.skip_ws_and_peek(), Some(b'[' | b'{'))
}

#[inline]
fn is_rfc8259_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

#[inline]
fn trim_rfc8259_ws(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() && is_rfc8259_ws(bytes[start]) {
        start += 1;
    }
    let mut end = bytes.len();
    while end > start && is_rfc8259_ws(bytes[end - 1]) {
        end -= 1;
    }
    &text[start..end]
}

#[inline]
fn stack_push_bit(stack: &mut [u64; 8], depth: usize, is_object: bool) {
    let word = depth / 64;
    let bit = depth % 64;
    if is_object {
        stack[word] |= 1u64 << bit;
    } else {
        stack[word] &= !(1u64 << bit);
    }
}

#[inline]
fn stack_top_is_object(stack: &[u64; 8], depth: usize) -> bool {
    let idx = depth - 1;
    (stack[idx / 64] & (1u64 << (idx % 64))) != 0
}

#[inline]
fn is_valid_json_container_cursor(bytes: &[u8], escaped: bool) -> bool {
    // Stack-only RFC 8259 JSON structural check (zero heap allocations, 64-byte bitset = 512 levels).
    const MAX_DEPTH: usize = 512;
    let mut stack = [0u64; 8];
    let mut depth = 0usize;
    let mut cursor = JsonCursor::new(bytes, escaped);
    let mut expect_value = true;
    let mut expect_key_or_end = false;
    let mut allow_empty_close = false;
    let mut expect_colon = false;

    while let Some((b, next_pos)) = cursor.peek_logical() {
        if is_rfc8259_ws(b) {
            cursor.idx = next_pos;
            continue;
        }
        if expect_colon {
            if b != b':' {
                return false;
            }
            expect_colon = false;
            expect_value = true;
            allow_empty_close = false;
            cursor.idx = next_pos;
            continue;
        }
        if expect_key_or_end {
            if b == b'}' {
                if !allow_empty_close || depth == 0 || !stack_top_is_object(&stack, depth) {
                    return false;
                }
                depth -= 1;
                expect_key_or_end = false;
                expect_value = false;
                allow_empty_close = false;
                cursor.idx = next_pos;
                if depth == 0 {
                    break;
                }
                continue;
            }
            if b != b'"' {
                return false;
            }
            if !skip_json_string_cursor(&mut cursor) {
                return false;
            }
            expect_key_or_end = false;
            allow_empty_close = false;
            expect_colon = true;
            continue;
        }
        if expect_value {
            match b {
                b'{' => {
                    if depth >= MAX_DEPTH {
                        return false;
                    }
                    stack_push_bit(&mut stack, depth, true);
                    depth += 1;
                    expect_value = false;
                    expect_key_or_end = true;
                    allow_empty_close = true;
                    cursor.idx = next_pos;
                }
                b'[' => {
                    if depth >= MAX_DEPTH {
                        return false;
                    }
                    stack_push_bit(&mut stack, depth, false);
                    depth += 1;
                    expect_value = true;
                    allow_empty_close = true;
                    cursor.idx = next_pos;
                }
                b']' => {
                    if !allow_empty_close || depth == 0 || stack_top_is_object(&stack, depth) {
                        return false;
                    }
                    depth -= 1;
                    expect_value = false;
                    allow_empty_close = false;
                    cursor.idx = next_pos;
                    if depth == 0 {
                        break;
                    }
                }
                b'"' => {
                    if !skip_json_string_cursor(&mut cursor) {
                        return false;
                    }
                    expect_value = false;
                    allow_empty_close = false;
                    if depth == 0 {
                        break;
                    }
                }
                b't' => {
                    if !consume_literal_cursor(&mut cursor, b"true") {
                        return false;
                    }
                    expect_value = false;
                    allow_empty_close = false;
                }
                b'f' => {
                    if !consume_literal_cursor(&mut cursor, b"false") {
                        return false;
                    }
                    expect_value = false;
                    allow_empty_close = false;
                }
                b'n' => {
                    if !consume_literal_cursor(&mut cursor, b"null") {
                        return false;
                    }
                    expect_value = false;
                    allow_empty_close = false;
                }
                b'-' | b'0'..=b'9' => {
                    if !skip_json_number_cursor(&mut cursor) {
                        return false;
                    }
                    expect_value = false;
                    allow_empty_close = false;
                }
                _ => return false,
            }
            continue;
        }
        match b {
            b',' => {
                if depth == 0 {
                    return false;
                }
                if stack_top_is_object(&stack, depth) {
                    expect_key_or_end = true;
                } else {
                    expect_value = true;
                }
                allow_empty_close = false;
                cursor.idx = next_pos;
            }
            b'}' => {
                if depth == 0 || !stack_top_is_object(&stack, depth) {
                    return false;
                }
                depth -= 1;
                cursor.idx = next_pos;
                if depth == 0 {
                    break;
                }
            }
            b']' => {
                if depth == 0 || stack_top_is_object(&stack, depth) {
                    return false;
                }
                depth -= 1;
                cursor.idx = next_pos;
                if depth == 0 {
                    break;
                }
            }
            _ => return false,
        }
    }
    if depth != 0 || expect_value || expect_key_or_end || expect_colon {
        return false;
    }
    while let Some((b, next_pos)) = cursor.peek_logical() {
        if !is_rfc8259_ws(b) {
            return false;
        }
        cursor.idx = next_pos;
    }
    cursor.idx == bytes.len()
}

#[inline]
fn consume_literal_cursor(cursor: &mut JsonCursor<'_>, lit: &[u8]) -> bool {
    for &expected in lit {
        let Some((b, next_pos)) = cursor.peek_logical() else {
            return false;
        };
        if b != expected {
            return false;
        }
        cursor.idx = next_pos;
    }
    true
}

#[inline]
fn skip_json_string_cursor(cursor: &mut JsonCursor<'_>) -> bool {
    let Some((b'"', next_pos)) = cursor.peek_logical() else {
        return false;
    };
    cursor.idx = next_pos;
    while let Some((b, next_pos)) = cursor.peek_logical() {
        cursor.idx = next_pos;
        if b < 0x20 {
            return false;
        }
        if b == b'\\' {
            let Some((esc, esc_next)) = cursor.peek_logical() else {
                return false;
            };
            cursor.idx = esc_next;
            match esc {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                b'u' => {
                    for _ in 0..4 {
                        let Some((hex, h_next)) = cursor.peek_logical() else {
                            return false;
                        };
                        if !hex.is_ascii_hexdigit() {
                            return false;
                        }
                        cursor.idx = h_next;
                    }
                }
                _ => return false,
            }
            continue;
        }
        if b == b'"' {
            return true;
        }
    }
    false
}

#[inline]
fn skip_json_number_cursor(cursor: &mut JsonCursor<'_>) -> bool {
    if let Some((b'-', next_pos)) = cursor.peek_logical() {
        cursor.idx = next_pos;
    }
    match cursor.peek_logical() {
        Some((b'0', next_pos)) => {
            cursor.idx = next_pos;
            if cursor
                .peek_logical()
                .is_some_and(|(b, _)| b.is_ascii_digit())
            {
                return false;
            }
        }
        Some((b'1'..=b'9', next_pos)) => {
            cursor.idx = next_pos;
            while let Some((b, n)) = cursor.peek_logical() {
                if !b.is_ascii_digit() {
                    break;
                }
                cursor.idx = n;
            }
        }
        _ => return false,
    }
    if let Some((b'.', next_pos)) = cursor.peek_logical() {
        cursor.idx = next_pos;
        let Some((d, d_next)) = cursor.peek_logical() else {
            return false;
        };
        if !d.is_ascii_digit() {
            return false;
        }
        cursor.idx = d_next;
        while let Some((b, n)) = cursor.peek_logical() {
            if !b.is_ascii_digit() {
                break;
            }
            cursor.idx = n;
        }
    }
    if let Some((b'e' | b'E', next_pos)) = cursor.peek_logical() {
        cursor.idx = next_pos;
        if let Some((b'+' | b'-', s_next)) = cursor.peek_logical() {
            cursor.idx = s_next;
        }
        let Some((d, d_next)) = cursor.peek_logical() else {
            return false;
        };
        if !d.is_ascii_digit() {
            return false;
        }
        cursor.idx = d_next;
        while let Some((b, n)) = cursor.peek_logical() {
            if !b.is_ascii_digit() {
                break;
            }
            cursor.idx = n;
        }
    }
    true
}

#[inline]
fn decode_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[inline]
fn decode_json_exact_key_cursor<'a>(
    bytes: &[u8],
    escaped: bool,
    out: &'a mut [u8],
) -> Option<&'a [u8]> {
    let mut cursor = JsonCursor::new(bytes, escaped);
    let mut out_len = 0usize;
    while let Some((b, next_pos)) = cursor.peek_logical() {
        if out_len >= out.len() {
            return None;
        }
        cursor.idx = next_pos;
        if b == b'\\' {
            let (esc, esc_next) = cursor.peek_logical()?;
            if esc == b'u' {
                cursor.idx = esc_next;
                let cp = read_four_hex_cursor(&mut cursor)?;
                if cp > 0x7f {
                    return None;
                }
                out[out_len] = cp as u8;
                out_len += 1;
                continue;
            }
            let mapped = match esc {
                b'/' => b'/',
                b'\\' => b'\\',
                b'"' => b'"',
                _ => return None,
            };
            cursor.idx = esc_next;
            out[out_len] = mapped;
            out_len += 1;
            continue;
        }
        if !b.is_ascii() {
            return None;
        }
        out[out_len] = b;
        out_len += 1;
    }
    Some(&out[..out_len])
}

#[inline]
fn decode_json_string_prefix_cursor<'a>(
    bytes: &[u8],
    escaped: bool,
    out: &'a mut [u8],
) -> &'a [u8] {
    let mut cursor = JsonCursor::new(bytes, escaped);
    let mut out_len = 0usize;
    while out_len < out.len() {
        let Some((b, next_pos)) = cursor.peek_logical() else {
            break;
        };
        cursor.idx = next_pos;
        if b == b'\\' {
            if let Some((esc, esc_next)) = cursor.peek_logical() {
                if esc == b'u' {
                    cursor.idx = esc_next;
                    if let Some(cp) = read_four_hex_cursor(&mut cursor) {
                        if cp <= 0x7f {
                            out[out_len] = cp as u8;
                            out_len += 1;
                            continue;
                        }
                    }
                    break;
                }
                let mapped = match esc {
                    b'/' => Some(b'/'),
                    b'\\' => Some(b'\\'),
                    b'"' => Some(b'"'),
                    _ => None,
                };
                if let Some(ch) = mapped {
                    cursor.idx = esc_next;
                    out[out_len] = ch;
                    out_len += 1;
                    continue;
                }
            }
        }
        out[out_len] = b;
        out_len += 1;
    }
    &out[..out_len]
}

#[inline]
fn read_four_hex_cursor(cursor: &mut JsonCursor<'_>) -> Option<u16> {
    let mut acc = 0u16;
    for _ in 0..4 {
        let (b, next_pos) = cursor.peek_logical()?;
        let nib = decode_hex_nibble(b)?;
        cursor.idx = next_pos;
        acc = (acc << 4) | (nib as u16);
    }
    Some(acc)
}

#[inline]
fn is_data_media_uri_cursor(bytes: &[u8], escaped: bool) -> bool {
    let mut cursor = JsonCursor::new(bytes, escaped);
    let _ = cursor.skip_ws_and_peek();
    let mut prefix = [0u8; 12];
    let head = decode_json_string_prefix_cursor(&bytes[cursor.pos()..], escaped, &mut prefix);
    starts_with_ignore_ascii_case(head, b"data:image/")
        || starts_with_ignore_ascii_case(head, b"data:video/")
        || starts_with_ignore_ascii_case(head, b"data:audio/")
}

#[inline]
fn starts_with_ignore_ascii_case(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

// @table:decisions object=TokenEstimationMediaPayloadKey module=token-estimation
#[rustfmt::skip]
const TOKEN_ESTIMATION_MEDIA_PAYLOAD_KEYS: &[(&str, bool)] = &[
    ("inlineData", true),
    ("inline_data", true),
    ("fileData", true),
    ("file_data", true),
];

// @table:decisions object=TokenEstimationMediaType module=token-estimation
#[rustfmt::skip]
const TOKEN_ESTIMATION_MEDIA_TYPES: &[(&str, bool)] = &[
    ("input_image", true),
    ("image_url", true),
    ("input_video", true),
    ("video_url", true),
    ("input_audio", true),
    ("audio_url", true),
    ("image", true),
    ("video", true),
    ("audio", true),
];

// @table:decisions object=TokenEstimationMediaUrlKey module=token-estimation
#[rustfmt::skip]
const TOKEN_ESTIMATION_MEDIA_URL_KEYS: &[(&str, bool)] = &[
    ("image_url", true),
    ("video_url", true),
    ("audio_url", true),
    ("url", true),
    ("data", true),
];

#[inline]
fn is_media_object(map: &serde_json::Map<String, Value>) -> bool {
    if map.keys().any(|key| {
        routecodex_v3_config::table_fsm::select(TOKEN_ESTIMATION_MEDIA_PAYLOAD_KEYS, |row| {
            row.0 == key
        })
        .is_some_and(|row| row.1)
    }) {
        return true;
    }
    if let Some(kind) = map.get("type").and_then(Value::as_str) {
        if routecodex_v3_config::table_fsm::select(TOKEN_ESTIMATION_MEDIA_TYPES, |row| {
            row.0.eq_ignore_ascii_case(kind)
        })
        .is_some_and(|row| row.1)
        {
            return true;
        }
    }
    for row in
        routecodex_v3_config::table_fsm::matching(&TOKEN_ESTIMATION_MEDIA_URL_KEYS, |row| row.1)
    {
        if let Some(value) = map.get(row.0) {
            if let Some(text) = value.as_str() {
                if is_data_media_uri_cursor(text.as_bytes(), false) {
                    return true;
                }
            } else if let Some(inner_url) = value.get("url").and_then(Value::as_str) {
                if is_data_media_uri_cursor(inner_url.as_bytes(), false) {
                    return true;
                }
            }
        }
    }
    false
}

pub(crate) fn estimate_v3_request_tokens(body: &Value) -> u64 {
    let mut count = ByteCount::default();
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for message in messages {
            count_message(message, &mut count);
        }
    }
    if let Some(contents) = body.get("contents").and_then(Value::as_array) {
        for content in contents {
            if let Some(role) = content.get("role").and_then(Value::as_str) {
                count.add_text(role);
            }
            if let Some(parts) = content.get("parts") {
                count_content(parts, &mut count);
            }
        }
    }
    let mut responses = ByteCount::default();
    if let Some(input) = body.get("input") {
        count_responses_context(input, &mut responses);
    }
    if let Some(input) = body
        .get("semantics")
        .and_then(|semantics| semantics.get("responses"))
        .and_then(|responses| responses.get("context"))
        .and_then(|context| context.get("input"))
        .and_then(Value::as_array)
    {
        let mut semantic = ByteCount::default();
        for item in input {
            count_responses_context(item, &mut semantic);
        }
        if semantic.tokens() > responses.tokens() {
            responses = semantic;
        }
    }
    let mut extras = ByteCount::default();
    count_request_extras(body, &mut extras);
    count.tokens().max(responses.tokens()) + extras.tokens()
}

pub(crate) fn estimate_v3_current_turn_tokens(body: &Value) -> u64 {
    let mut count = ByteCount::default();
    let semantic_input = body
        .get("semantics")
        .and_then(|semantics| semantics.get("responses"))
        .and_then(|responses| responses.get("context"))
        .and_then(|context| context.get("input"))
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty());

    if let Some(messages) = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        let start = current_chat_start(messages);
        for message in &messages[start..] {
            count_message(message, &mut count);
        }
    } else if let Some(input) = body
        .get("input")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        let start = current_responses_start(input);
        for item in &input[start..] {
            count_responses_context(item, &mut count);
        }
    } else if let Some(input) = body
        .get("input")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    {
        count.add_text_excluding_json_media(input);
    } else if let Some(input) = semantic_input {
        let start = current_responses_start(input);
        for item in &input[start..] {
            count_responses_context(item, &mut count);
        }
    } else if let Some(contents) = body
        .get("contents")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    {
        let start = current_gemini_start(contents);
        for content in &contents[start..] {
            if let Some(role) = content.get("role").and_then(Value::as_str) {
                count.add_text(role);
            }
            if let Some(parts) = content.get("parts") {
                count_content(parts, &mut count);
            }
        }
    } else if let Some(prompt) = body.get("prompt").and_then(Value::as_str) {
        count.add_text(prompt);
    }
    let mut extras = ByteCount::default();
    count_request_extras(body, &mut extras);
    count.tokens() + extras.tokens()
}

fn count_request_extras(body: &Value, count: &mut ByteCount) {
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        for tool in tools {
            count_structured(tool, count);
        }
    }
    if let Some(parameters) = body.get("parameters") {
        count_structured(parameters, count);
    }
    if let Some(instructions) = body.get("instructions") {
        count_content(instructions, count);
    }
}

fn current_chat_start(items: &[Value]) -> usize {
    let Some(mut start) = items
        .iter()
        .rposition(routecodex_v3_route_classifier::is_chat_user_entry)
    else {
        return 0;
    };
    while start > 0 && routecodex_v3_route_classifier::is_chat_user_entry(&items[start - 1]) {
        start -= 1;
    }
    start
}

fn current_responses_start(items: &[Value]) -> usize {
    let Some(mut start) = items
        .iter()
        .rposition(routecodex_v3_route_classifier::is_responses_user_entry)
    else {
        return 0;
    };
    while start > 0 && routecodex_v3_route_classifier::is_responses_user_entry(&items[start - 1]) {
        start -= 1;
    }
    start
}

fn current_gemini_start(items: &[Value]) -> usize {
    let Some(mut start) = items
        .iter()
        .rposition(routecodex_v3_route_classifier::is_gemini_user_entry)
    else {
        return 0;
    };
    while start > 0 && routecodex_v3_route_classifier::is_gemini_user_entry(&items[start - 1]) {
        start -= 1;
    }
    start
}

fn count_message(message: &Value, count: &mut ByteCount) {
    if let Some(role) = message.get("role").and_then(Value::as_str) {
        count.add_text(role);
    }
    if let Some(content) = message.get("content") {
        count_content(content, count);
    }
    if let Some(tool_calls) = message.get("tool_calls") {
        count_structured(tool_calls, count);
    }
    for key in ["name", "tool_call_id"] {
        if let Some(value) = message.get(key).and_then(Value::as_str) {
            count.add_text(value);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesContextItemKind {
    Message,
    FunctionCall,
    FunctionCallOutput,
    ToolCallOutput,
    CustomToolCall,
    CustomToolCallOutput,
    Reasoning,
    InputText,
    Text,
}

fn count_responses_message_item(map: &serde_json::Map<String, Value>, count: &mut ByteCount) {
    if let Some(role) = map.get("role").and_then(Value::as_str) {
        count.add_text(role);
    }
    if let Some(content) = map.get("content") {
        count_content(content, count);
    }
}

fn count_responses_function_call_item(map: &serde_json::Map<String, Value>, count: &mut ByteCount) {
    for key in ["name", "arguments"] {
        if let Some(value) = map.get(key).and_then(Value::as_str) {
            count.add_text(value);
        }
    }
}

fn count_responses_output_item(map: &serde_json::Map<String, Value>, count: &mut ByteCount) {
    if let Some(output) = map.get("output") {
        count_content(output, count);
    }
}

fn count_responses_custom_tool_call_item(
    map: &serde_json::Map<String, Value>,
    count: &mut ByteCount,
) {
    if let Some(name) = map.get("name").and_then(Value::as_str) {
        count.add_text(name);
    }
    if let Some(input) = map.get("input") {
        count_content(input, count);
    }
}

fn count_responses_reasoning_item(map: &serde_json::Map<String, Value>, count: &mut ByteCount) {
    if let Some(summary) = map.get("summary") {
        count_content(summary, count);
    }
    if let Some(content) = map.get("content") {
        count_content(content, count);
    }
}

fn count_responses_text_item(map: &serde_json::Map<String, Value>, count: &mut ByteCount) {
    if let Some(text) = map.get("text") {
        count_content(text, count);
    }
}

// @table:decisions object=ResponsesContextItemCounter module=token-estimation
const RESPONSES_CONTEXT_ITEM_COUNTERS: &[(&str, ResponsesContextItemKind)] = &[
    ("message", ResponsesContextItemKind::Message),
    ("function_call", ResponsesContextItemKind::FunctionCall),
    (
        "function_call_output",
        ResponsesContextItemKind::FunctionCallOutput,
    ),
    ("tool_call_output", ResponsesContextItemKind::ToolCallOutput),
    ("custom_tool_call", ResponsesContextItemKind::CustomToolCall),
    (
        "custom_tool_call_output",
        ResponsesContextItemKind::CustomToolCallOutput,
    ),
    ("reasoning", ResponsesContextItemKind::Reasoning),
    ("input_text", ResponsesContextItemKind::InputText),
    ("text", ResponsesContextItemKind::Text),
];
fn count_responses_context(value: &Value, count: &mut ByteCount) {
    match value {
        Value::Object(map) => {
            if is_media_object(map) {
                if let Some(kind) = map.get("type").and_then(Value::as_str) {
                    count.add_text(kind);
                }
                return;
            }
            if let Some(counter) =
                routecodex_v3_config::table_fsm::select(RESPONSES_CONTEXT_ITEM_COUNTERS, |row| {
                    Some(row.0) == map.get("type").and_then(Value::as_str)
                })
            {
                match counter.1 {
                    ResponsesContextItemKind::Message => count_responses_message_item(map, count),
                    ResponsesContextItemKind::FunctionCall => {
                        count_responses_function_call_item(map, count)
                    }
                    ResponsesContextItemKind::FunctionCallOutput => {
                        count_responses_output_item(map, count)
                    }
                    ResponsesContextItemKind::ToolCallOutput => {
                        count_responses_output_item(map, count)
                    }
                    ResponsesContextItemKind::CustomToolCall => {
                        count_responses_custom_tool_call_item(map, count)
                    }
                    ResponsesContextItemKind::CustomToolCallOutput => {
                        count_responses_output_item(map, count)
                    }
                    ResponsesContextItemKind::Reasoning => {
                        count_responses_reasoning_item(map, count)
                    }
                    ResponsesContextItemKind::InputText => count_responses_text_item(map, count),
                    ResponsesContextItemKind::Text => count_responses_text_item(map, count),
                }
            } else {
                count_structured(value, count);
            }
        }
        Value::Array(items) => {
            for item in items {
                count_responses_context(item, count);
            }
        }
        _ => match value {
            Value::String(text) => count.add_text_excluding_json_media(text),
            _ => count_content(value, count),
        },
    }
}

fn count_content(value: &Value, count: &mut ByteCount) {
    match value {
        Value::String(text) => count.add_text_excluding_json_media(text),
        Value::Array(items) => {
            for item in items {
                count_content(item, count);
            }
        }
        Value::Object(map) => {
            if is_media_object(map) {
                return;
            }
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                count.add_text_excluding_json_media(text);
            } else if let Some(content) = map.get("content").and_then(Value::as_str) {
                count.add_text_excluding_json_media(content);
            } else {
                count_structured(value, count);
            }
        }
        _ => {}
    }
}

fn count_structured(value: &Value, count: &mut ByteCount) {
    match value {
        Value::Null => {}
        Value::Bool(value) => count.add_text(if *value { "true" } else { "false" }),
        Value::Number(value) => {
            // A finite JSON number's shortest decimal representation fits in 32 bytes.
            let mut buffer = [0u8; 32];
            let mut remaining = &mut buffer[..];
            write!(&mut remaining, "{value}").expect("JSON number fits the stack buffer");
            count.ascii += 32 - remaining.len();
        }
        Value::String(value) => count.add_text(value),
        Value::Array(values) => {
            for value in values {
                count_structured(value, count);
            }
        }
        Value::Object(map) => {
            if is_media_object(map) {
                return;
            }
            for (key, value) in map {
                count.add_text(key);
                count_structured(value, count);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn p5_ws2_large_json_string_tool_output_counts_borrowed_bytes() {
        let output = serde_json::to_string(&json!({"result":"abcd".repeat(262_144)})).unwrap();
        let expected = (output.len() / 4) as u64;
        let request = json!({"input":[{"type":"function_call_output","output":output}]});
        assert_eq!(estimate_v3_request_tokens(&request), expected);
        assert_eq!(estimate_v3_current_turn_tokens(&request), expected);
    }

    #[test]
    fn p5_ws2_structured_numbers_match_decimal_byte_count() {
        for value in [
            json!(i64::MIN),
            json!(u64::MAX),
            json!(f64::MAX),
            json!(1.25),
            json!(-0.0),
        ] {
            let mut count = ByteCount::default();
            count_structured(&value, &mut count);
            assert_eq!(count.ascii, value.to_string().len());
            assert_eq!(count.non_ascii, 0);
        }
    }

    #[test]
    fn p5_ws2_token_ascii_non_ascii_byte_formula() {
        for (text, expected) in [("abcd", 1), ("中文", 3), ("abcd中文", 4)] {
            let mut bytes = ByteCount::default();
            bytes.add_text(text);
            assert_eq!(bytes.tokens(), expected);
            // The request estimator also counts the four-byte role.
            assert_eq!(
                estimate_v3_request_tokens(&json!({"messages":[{"role":"user","content":text}]})),
                expected + 1
            );
        }
    }

    #[test]
    fn p5_ws2_token_current_turn_borrows_chat_slice() {
        let request = json!({"messages":[{"role":"user","content":"old"},{"role":"assistant","content":"answer"},{"role":"user","content":"current"}]});
        assert!(estimate_v3_current_turn_tokens(&request) < estimate_v3_request_tokens(&request));
    }

    #[test]
    fn p5_ws2_token_current_turn_borrows_responses_slice() {
        let request = json!({"input":[{"role":"user","content":"old"},{"role":"assistant","content":"answer"},{"role":"user","content":"current"},{"type":"function_call_output","output":"result"}]});
        assert!(estimate_v3_current_turn_tokens(&request) > 0);
    }

    #[test]
    fn p5_ws2_token_gemini_and_prompt_paths_remain_supported() {
        assert!(
            estimate_v3_current_turn_tokens(
                &json!({"contents":[{"role":"user","parts":[{"text":"hello"}]}]})
            ) > 0
        );
        assert!(estimate_v3_current_turn_tokens(&json!({"prompt":"hello"})) > 0);
    }

    #[test]
    fn p5_ws2_token_semantic_only_and_anthropic_tool_result_preserve_current_turn() {
        for base in [
            json!({}),
            json!({"input": []}),
            json!({"input": ""}),
            json!({"input": "   "}),
        ] {
            let mut semantic_only = base;
            semantic_only["semantics"] = json!({
                "responses": {
                    "context": {
                        "input": [
                            {"role": "user", "content": "x".repeat(800_000)}
                        ]
                    }
                }
            });
            assert!(estimate_v3_current_turn_tokens(&semantic_only) >= 180_000);
        }

        let anthropic_tool_continuation = json!({
            "messages": [
                {"role": "user", "content": "y".repeat(800_000)},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "t1", "name": "read", "input": {}}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]}
            ]
        });
        assert!(estimate_v3_current_turn_tokens(&anthropic_tool_continuation) >= 180_000);

        for current in [
            json!({"type": "input_text", "text": "short"}),
            json!({"type": "text", "text": "short"}),
            json!({"type": "OUTPUT_TEXT", "text": "short"}),
            json!({"type": " output_text ", "text": "short"}),
        ] {
            let roleless_current_turn = json!({
                "input": [
                    {"role": "user", "content": "z".repeat(800_000)},
                    {"role": "assistant", "content": "ok"},
                    current
                ]
            });
            assert!(estimate_v3_request_tokens(&roleless_current_turn) >= 180_000);
            assert!(estimate_v3_current_turn_tokens(&roleless_current_turn) < 100);
        }

        for non_user in [
            json!({"type": "output_text", "text": "assistant reply"}),
            json!({"type": "input_audio", "input_audio": {"data": "abc", "format": "wav"}}),
            json!({"type": "input_video", "video_url": "data:video/mp4;base64,AAAA"}),
        ] {
            assert!(!routecodex_v3_route_classifier::is_responses_user_entry(
                &non_user
            ));
            let non_user_turn = json!({
                "input": [
                    {"role": "user", "content": "z".repeat(800_000)},
                    {"role": "assistant", "content": "ok"},
                    non_user
                ]
            });
            assert!(estimate_v3_current_turn_tokens(&non_user_turn) >= 180_000);
        }

        let mut key_buf = [0u8; 16];
        assert_eq!(
            decode_json_exact_key_cursor(b"image_url", false, &mut key_buf),
            Some(&b"image_url"[..])
        );
        assert_eq!(
            decode_json_exact_key_cursor("image_urlé".as_bytes(), false, &mut key_buf),
            None
        );
        assert_eq!(
            decode_json_exact_key_cursor(br#"image_url\u00e9"#, false, &mut key_buf),
            None
        );
    }
}
