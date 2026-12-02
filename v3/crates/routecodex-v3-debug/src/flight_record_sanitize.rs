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
    ) || compact.ends_with("apikey")
        || compact.ends_with("accesstoken")
        || compact.ends_with("refreshtoken")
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
    /// diagnostics. Known credentials are replaced even when echoed unlabelled.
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
                    let begin = pos + usize::from(bytes.get(pos) == Some(&b' '));
                    let mut end = begin;
                    while end < bytes.len() && !b" \t\r\n\"',;<>}".contains(&bytes[end]) {
                        end += 1;
                    }
                    if begin > pos && end > begin {
                        spans.push((begin, end));
                    }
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

    pub fn sse(&mut self, bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
        let text = std::str::from_utf8(bytes).map_err(|_| "artifact is not UTF-8")?;
        let mut output = String::new();
        for line in text.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if data == "[DONE]" {
                    output.push_str("data: [DONE]");
                } else {
                    output.push_str("data: ");
                    output.push_str(
                        std::str::from_utf8(&self.json(data.as_bytes())?)
                            .map_err(|_| "artifact is not UTF-8")?
                            .replace('\n', "")
                            .as_str(),
                    );
                }
            } else if line.is_empty()
                || line.starts_with("event:")
                || line.starts_with("id:")
                || line.starts_with("retry:")
                || line.starts_with(':')
            {
                output.push_str(&self.clean_text(line));
            } else {
                return Err("unrecognized SSE artifact");
            }
            output.push('\n');
        }
        Ok(output.into_bytes())
    }
}
