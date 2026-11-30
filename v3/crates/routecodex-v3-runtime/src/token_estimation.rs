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
            || !is_valid_json_container_no_alloc(trimmed.as_bytes())
        {
            self.add_text(text);
            return;
        }
        let bytes = text.as_bytes();
        let mut idx = 0usize;
        let mut expect_inline_data_obj = false;
        let mut inline_data_brace_depth = 0usize;
        let mut expect_file_data_obj = false;
        let mut file_data_brace_depth = 0usize;
        let mut expect_media_data_value = false;
        let mut expect_media_url_obj = false;
        let mut media_url_brace_depth = 0usize;
        while idx < bytes.len() {
            let b = bytes[idx];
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
                } else if !b.is_ascii_whitespace() && b != b':' {
                    expect_inline_data_obj = false;
                    expect_file_data_obj = false;
                    expect_media_data_value = false;
                    expect_media_url_obj = false;
                }
                self.add_byte(b);
                idx += 1;
                continue;
            }
            let str_start = idx;
            idx += 1;
            let content_start = idx;
            while idx < bytes.len() {
                if bytes[idx] == b'\\' {
                    idx = (idx + 2).min(bytes.len());
                    continue;
                }
                if bytes[idx] == b'"' {
                    break;
                }
                idx += 1;
            }
            let content_end = idx;
            if idx < bytes.len() && bytes[idx] == b'"' {
                idx += 1;
            }
            let content = &bytes[content_start..content_end];
            // Check if this string is followed by ':' (a JSON object key).
            let mut lookahead = idx;
            while lookahead < bytes.len() && bytes[lookahead].is_ascii_whitespace() {
                lookahead += 1;
            }
            let is_key = lookahead < bytes.len() && bytes[lookahead] == b':';
            if is_key {
                let mut key_buf = [0u8; 16];
                let key_bytes = decode_json_string_prefix(content, &mut key_buf);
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
                for &ch in &bytes[str_start..idx] {
                    self.add_byte(ch);
                }
            } else if expect_media_data_value || is_data_media_uri_bytes(content) {
                expect_media_data_value = false;
                expect_media_url_obj = false;
                // Keep only the enclosing quotes so structure token count stays intact.
                self.ascii += 2;
            } else {
                expect_inline_data_obj = false;
                expect_file_data_obj = false;
                expect_media_data_value = false;
                expect_media_url_obj = false;
                if starts_with_escaped_json_container(content)
                    && is_valid_escaped_json_container_no_alloc(content)
                {
                    self.ascii += 2;
                    self.add_escaped_json_excluding_media(content);
                } else {
                    for &ch in &bytes[str_start..idx] {
                        self.add_byte(ch);
                    }
                }
            }
        }
    }

    fn add_escaped_json_excluding_media(&mut self, bytes: &[u8]) {
        let mut idx = 0usize;
        let mut expect_inline_data_obj = false;
        let mut inline_data_brace_depth = 0usize;
        let mut expect_file_data_obj = false;
        let mut file_data_brace_depth = 0usize;
        let mut expect_media_data_value = false;
        let mut expect_media_url_obj = false;
        let mut media_url_brace_depth = 0usize;
        while idx < bytes.len() {
            let b = bytes[idx];
            // In a 1-level escaped JSON string, an inner quote is `\"`.
            if !(b == b'\\' && bytes.get(idx + 1) == Some(&b'"')) {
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
                self.add_byte(b);
                idx += 1;
                continue;
            }
            let str_start = idx;
            idx += 2; // skip `\"`
            let content_start = idx;
            while idx < bytes.len() {
                if bytes[idx] == b'\\' {
                    if bytes.get(idx + 1) == Some(&b'"') {
                        break;
                    }
                    // Escaped backslash `\\` followed by escaped char: skip `\\` pair.
                    if bytes.get(idx + 1) == Some(&b'\\') {
                        idx = (idx + 4).min(bytes.len());
                        continue;
                    }
                    idx = (idx + 2).min(bytes.len());
                    continue;
                }
                idx += 1;
            }
            let content_end = idx;
            if bytes.get(idx) == Some(&b'\\') && bytes.get(idx + 1) == Some(&b'"') {
                idx += 2;
            }
            let content = &bytes[content_start..content_end];
            let mut lookahead = idx;
            while lookahead < bytes.len() && is_rfc8259_ws(bytes[lookahead]) {
                lookahead += 1;
            }
            let is_key = lookahead < bytes.len() && bytes[lookahead] == b':';
            if is_key {
                let mut key_buf = [0u8; 16];
                let key_bytes = decode_escaped_json_key_prefix(content, &mut key_buf);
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
                for &ch in &bytes[str_start..idx] {
                    self.add_byte(ch);
                }
            } else if expect_media_data_value || is_escaped_data_media_uri_bytes(content) {
                expect_media_data_value = false;
                expect_media_url_obj = false;
                self.ascii += 4; // enclosing `\"...\"`
            } else {
                expect_inline_data_obj = false;
                expect_file_data_obj = false;
                expect_media_data_value = false;
                expect_media_url_obj = false;
                for &ch in &bytes[str_start..idx] {
                    self.add_byte(ch);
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

#[inline]
fn starts_with_escaped_json_container(bytes: &[u8]) -> bool {
    let mut i = 0usize;
    while i < bytes.len() && is_rfc8259_ws(bytes[i]) {
        i += 1;
    }
    matches!(bytes.get(i), Some(b'[' | b'{'))
}

#[inline]
fn decode_escaped_json_key_prefix<'a>(bytes: &[u8], out: &'a mut [u8]) -> &'a [u8] {
    // Unescape 1 level (`\\` -> `\`, `\/` -> `/`, etc.) then decode JSON string prefix.
    let mut tmp = [0u8; 32];
    let mut tmp_len = 0usize;
    let mut i = 0usize;
    while i < bytes.len() && tmp_len < tmp.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'\\' => {
                    tmp[tmp_len] = b'\\';
                    tmp_len += 1;
                    i += 2;
                    continue;
                }
                b'/' => {
                    tmp[tmp_len] = b'/';
                    tmp_len += 1;
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        tmp[tmp_len] = bytes[i];
        tmp_len += 1;
        i += 1;
    }
    decode_json_string_prefix(&tmp[..tmp_len], out)
}

#[inline]
fn is_escaped_data_media_uri_bytes(bytes: &[u8]) -> bool {
    let mut prefix = [0u8; 12];
    let head = decode_escaped_json_key_prefix(bytes, &mut prefix);
    starts_with_ignore_ascii_case(head, b"data:image/")
        || starts_with_ignore_ascii_case(head, b"data:video/")
        || starts_with_ignore_ascii_case(head, b"data:audio/")
}

#[inline]
fn is_valid_escaped_json_container_no_alloc(bytes: &[u8]) -> bool {
    // Quick stack-only check for 1-level escaped JSON container (`\"` is quote, `\\` is backslash).
    // Requires balanced `{}`/`[]` and at least one `\"` key/string.
    const MAX_DEPTH: usize = 512;
    let mut stack = [0u64; 8];
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() && is_rfc8259_ws(bytes[i]) {
        i += 1;
    }
    if !matches!(bytes.get(i), Some(b'[' | b'{')) {
        return false;
    }
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && bytes.get(i + 1) == Some(&b'"') {
            i += 2;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    if bytes.get(i + 1) == Some(&b'"') {
                        i += 2;
                        break;
                    }
                    if bytes.get(i + 1) == Some(&b'\\') {
                        i += 4;
                        continue;
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
            continue;
        }
        match b {
            b'{' => {
                if depth >= MAX_DEPTH {
                    return false;
                }
                stack_push_bit(&mut stack, depth, true);
                depth += 1;
            }
            b'[' => {
                if depth >= MAX_DEPTH {
                    return false;
                }
                stack_push_bit(&mut stack, depth, false);
                depth += 1;
            }
            b'}' => {
                if depth == 0 || !stack_top_is_object(&stack, depth) {
                    return false;
                }
                depth -= 1;
                if depth == 0 {
                    i += 1;
                    break;
                }
            }
            b']' => {
                if depth == 0 || stack_top_is_object(&stack, depth) {
                    return false;
                }
                depth -= 1;
                if depth == 0 {
                    i += 1;
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if depth != 0 {
        return false;
    }
    while i < bytes.len() {
        if !is_rfc8259_ws(bytes[i]) {
            return false;
        }
        i += 1;
    }
    true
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
fn is_valid_json_container_no_alloc(bytes: &[u8]) -> bool {
    // Stack-only RFC 8259 JSON structural check (zero heap allocations, 64-byte bitset = 512 levels).
    const MAX_DEPTH: usize = 512;
    let mut stack = [0u64; 8];
    let mut depth = 0usize;
    let mut i = 0usize;
    let mut expect_value = true;
    let mut expect_key_or_end = false;
    let mut allow_empty_close = false;
    let mut expect_colon = false;

    while i < bytes.len() {
        let b = bytes[i];
        if is_rfc8259_ws(b) {
            i += 1;
            continue;
        }
        if expect_colon {
            if b != b':' {
                return false;
            }
            expect_colon = false;
            expect_value = true;
            allow_empty_close = false;
            i += 1;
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
                i += 1;
                if depth == 0 {
                    break;
                }
                continue;
            }
            if b != b'"' {
                return false;
            }
            let Some(next_i) = skip_json_string_no_alloc(bytes, i) else {
                return false;
            };
            i = next_i;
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
                    i += 1;
                }
                b'[' => {
                    if depth >= MAX_DEPTH {
                        return false;
                    }
                    stack_push_bit(&mut stack, depth, false);
                    depth += 1;
                    expect_value = true;
                    allow_empty_close = true;
                    i += 1;
                }
                b']' => {
                    if !allow_empty_close || depth == 0 || stack_top_is_object(&stack, depth) {
                        return false;
                    }
                    depth -= 1;
                    expect_value = false;
                    allow_empty_close = false;
                    i += 1;
                    if depth == 0 {
                        break;
                    }
                }
                b'"' => {
                    let Some(next_i) = skip_json_string_no_alloc(bytes, i) else {
                        return false;
                    };
                    i = next_i;
                    expect_value = false;
                    allow_empty_close = false;
                    if depth == 0 {
                        break;
                    }
                }
                b't' if bytes[i..].starts_with(b"true") => {
                    i += 4;
                    expect_value = false;
                    allow_empty_close = false;
                }
                b'f' if bytes[i..].starts_with(b"false") => {
                    i += 5;
                    expect_value = false;
                    allow_empty_close = false;
                }
                b'n' if bytes[i..].starts_with(b"null") => {
                    i += 4;
                    expect_value = false;
                    allow_empty_close = false;
                }
                b'-' | b'0'..=b'9' => {
                    let Some(next_i) = skip_json_number_no_alloc(bytes, i) else {
                        return false;
                    };
                    i = next_i;
                    expect_value = false;
                    allow_empty_close = false;
                }
                _ => return false,
            }
            continue;
        }
        // After a value inside an object or array, expect ',' or closing delimiter.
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
                i += 1;
            }
            b'}' => {
                if depth == 0 || !stack_top_is_object(&stack, depth) {
                    return false;
                }
                depth -= 1;
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            b']' => {
                if depth == 0 || stack_top_is_object(&stack, depth) {
                    return false;
                }
                depth -= 1;
                i += 1;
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
    while i < bytes.len() {
        if !is_rfc8259_ws(bytes[i]) {
            return false;
        }
        i += 1;
    }
    true
}

#[inline]
fn skip_json_string_no_alloc(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x20 {
            return None;
        }
        if b == b'\\' {
            if i + 1 >= bytes.len() {
                return None;
            }
            match bytes[i + 1] {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                    i += 2;
                    continue;
                }
                b'u' => {
                    if i + 5 >= bytes.len()
                        || !bytes[i + 2].is_ascii_hexdigit()
                        || !bytes[i + 3].is_ascii_hexdigit()
                        || !bytes[i + 4].is_ascii_hexdigit()
                        || !bytes[i + 5].is_ascii_hexdigit()
                    {
                        return None;
                    }
                    i += 6;
                    continue;
                }
                _ => return None,
            }
        }
        if b == b'"' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

#[inline]
fn skip_json_number_no_alloc(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    match bytes.get(i) {
        Some(&b'0') => {
            i += 1;
            if bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        Some(b'1'..=b'9') => {
            i += 1;
            while bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
                i += 1;
            }
        }
        _ => return None,
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        if !bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
            return None;
        }
        while bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(&b'e' | &b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(&b'+' | &b'-')) {
            i += 1;
        }
        if !bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
            return None;
        }
        while bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
            i += 1;
        }
    }
    Some(i)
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
fn decode_json_string_prefix<'a>(bytes: &[u8], out: &'a mut [u8]) -> &'a [u8] {
    let mut out_len = 0usize;
    let mut i = 0usize;
    while i < bytes.len() && out_len < out.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'u' && i + 5 < bytes.len() {
                if let (Some(h0), Some(h1), Some(h2), Some(h3)) = (
                    decode_hex_nibble(bytes[i + 2]),
                    decode_hex_nibble(bytes[i + 3]),
                    decode_hex_nibble(bytes[i + 4]),
                    decode_hex_nibble(bytes[i + 5]),
                ) {
                    let cp =
                        ((h0 as u16) << 12) | ((h1 as u16) << 8) | ((h2 as u16) << 4) | (h3 as u16);
                    if cp <= 0x7f {
                        out[out_len] = cp as u8;
                        out_len += 1;
                        i += 6;
                        continue;
                    }
                }
            }
            let escaped = match bytes[i + 1] {
                b'/' => Some(b'/'),
                b'\\' => Some(b'\\'),
                b'"' => Some(b'"'),
                _ => None,
            };
            if let Some(ch) = escaped {
                out[out_len] = ch;
                out_len += 1;
                i += 2;
                continue;
            }
        }
        out[out_len] = bytes[i];
        out_len += 1;
        i += 1;
    }
    &out[..out_len]
}

#[inline]
fn is_data_media_uri_bytes(bytes: &[u8]) -> bool {
    let trimmed = trim_ascii_start(bytes);
    let mut prefix = [0u8; 12];
    let head = decode_json_string_prefix(trimmed, &mut prefix);
    starts_with_ignore_ascii_case(head, b"data:image/")
        || starts_with_ignore_ascii_case(head, b"data:video/")
        || starts_with_ignore_ascii_case(head, b"data:audio/")
}

#[inline]
fn trim_ascii_start(mut bytes: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

#[inline]
fn starts_with_ignore_ascii_case(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

#[inline]
fn is_media_object(map: &serde_json::Map<String, Value>) -> bool {
    if map.contains_key("inlineData")
        || map.contains_key("inline_data")
        || map.contains_key("fileData")
        || map.contains_key("file_data")
    {
        return true;
    }
    if let Some(kind) = map.get("type").and_then(Value::as_str) {
        if kind.eq_ignore_ascii_case("input_image")
            || kind.eq_ignore_ascii_case("image_url")
            || kind.eq_ignore_ascii_case("input_video")
            || kind.eq_ignore_ascii_case("video_url")
            || kind.eq_ignore_ascii_case("input_audio")
            || kind.eq_ignore_ascii_case("audio_url")
            || kind.eq_ignore_ascii_case("image")
            || kind.eq_ignore_ascii_case("video")
            || kind.eq_ignore_ascii_case("audio")
        {
            return true;
        }
    }
    for key in ["image_url", "video_url", "audio_url", "url", "data"] {
        if let Some(value) = map.get(key) {
            if let Some(text) = value.as_str() {
                if is_data_media_uri_bytes(text.as_bytes()) {
                    return true;
                }
            } else if let Some(inner_url) = value.get("url").and_then(Value::as_str) {
                if is_data_media_uri_bytes(inner_url.as_bytes()) {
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

fn is_chat_user_turn(item: &Value) -> bool {
    if item.get("role").and_then(Value::as_str) != Some("user") {
        return false;
    }
    if let Some(parts) = item.get("content").and_then(Value::as_array) {
        let has_tool_result = parts
            .iter()
            .any(|part| part.get("type").and_then(Value::as_str) == Some("tool_result"));
        if has_tool_result {
            return false;
        }
    }
    true
}

fn current_chat_start(items: &[Value]) -> usize {
    let Some(mut start) = items.iter().rposition(is_chat_user_turn) else {
        return 0;
    };
    while start > 0 && is_chat_user_turn(&items[start - 1]) {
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
        .rposition(|item| item.get("role").and_then(Value::as_str) == Some("user"))
    else {
        return 0;
    };
    while start > 0 && items[start - 1].get("role").and_then(Value::as_str) == Some("user") {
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

fn count_responses_context(value: &Value, count: &mut ByteCount) {
    match value {
        Value::Object(map) => {
            if is_media_object(map) {
                if let Some(kind) = map.get("type").and_then(Value::as_str) {
                    count.add_text(kind);
                }
                return;
            }
            match map.get("type").and_then(Value::as_str) {
                Some("message") => {
                    if let Some(role) = map.get("role").and_then(Value::as_str) {
                        count.add_text(role);
                    }
                    if let Some(content) = map.get("content") {
                        count_content(content, count);
                    }
                }
                Some("function_call") => {
                    for key in ["name", "arguments"] {
                        if let Some(value) = map.get(key).and_then(Value::as_str) {
                            count.add_text(value);
                        }
                    }
                }
                Some("function_call_output") | Some("tool_call_output") => {
                    if let Some(output) = map.get("output") {
                        count_content(output, count);
                    }
                }
                Some("custom_tool_call") => {
                    if let Some(name) = map.get("name").and_then(Value::as_str) {
                        count.add_text(name);
                    }
                    if let Some(input) = map.get("input") {
                        count_content(input, count);
                    }
                }
                Some("custom_tool_call_output") => {
                    if let Some(output) = map.get("output") {
                        count_content(output, count);
                    }
                }
                Some("reasoning") => {
                    if let Some(summary) = map.get("summary") {
                        count_content(summary, count);
                    }
                    if let Some(content) = map.get("content") {
                        count_content(content, count);
                    }
                }
                Some("input_text") | Some("text") => {
                    if let Some(text) = map.get("text") {
                        count_content(text, count);
                    }
                }
                _ => count_structured(value, count),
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
    }
}
