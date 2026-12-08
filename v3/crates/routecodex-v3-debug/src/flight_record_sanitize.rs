//! Persistence-only sanitization. Errors never contain source bytes.
use serde_json::Value;
use std::collections::BTreeSet;

const REDACTED: &str = "[REDACTED]";

pub fn is_credential_field(name: &str) -> bool {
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
        && (compact.ends_with("token") || compact.ends_with("secret") || compact.ends_with("key")))
}

#[derive(Default)]
pub struct FlightRecordSanitizer {
    secrets: BTreeSet<String>,
}

impl FlightRecordSanitizer {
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
                let _ = self.clean_text(text);
            }
            _ => {}
        }
    }

    fn collect(&mut self, value: &Value) {
        match value {
            Value::String(s) if !s.is_empty() => {
                self.secrets.insert(s.clone());
                if let Some((scheme, token)) = s.split_once(' ') {
                    if scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic")
                    {
                        self.secrets.insert(token.to_string());
                    }
                }
                for part in s.split(';') {
                    if let Some((_, token)) = part.trim().split_once('=') {
                        if !token.is_empty() {
                            self.secrets.insert(token.to_string());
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
        let mut output = input.to_string();
        // Work backwards so byte offsets remain valid. ASCII delimiters are
        // always UTF-8 boundaries, including in otherwise non-ASCII messages.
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
                let query_parameter = input[..start]
                    .rfind(['?', '&'])
                    .is_some_and(|delimiter| input[delimiter..].find([' ', '\n', '\r']).is_none());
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
                if (is_credential_field(key) || generic_query_secret)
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
                    // Query values end at whitespace; header diagnostics may
                    // contain an auth scheme followed by a token.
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
}
