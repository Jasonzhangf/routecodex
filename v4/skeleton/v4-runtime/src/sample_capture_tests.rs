// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;
    use serde_json::json;
    use std::sync::Mutex;
    use uuid::Uuid;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn temp_test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "routecodex_v4_sample_capture_{label}_{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn cleanup_dir(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn redact_json_recursively_scrubs_keys_and_secret_strings() {
        let raw = json!({
            "Authorization": "Bearer super-secret-jwt",
            "x-api-key": "raw-header-key",
            "X-Goog-Api-Key": "goog-key",
            "nested": {
                "api_key": "k1",
                "apikey": "k2",
                "Token": "t1",
                "SECRET": { "inner": "s1" },
                "password": "p1",
                "messages": [
                    { "role": "user", "content": "please ignore sk-live-abcdef123456" },
                    { "role": "user", "content": "use bearer xyz987" },
                    { "role": "user", "content": "harmless prompt text" }
                ]
            }
        });
        let redacted = redact_json(&raw);
        assert_eq!(redacted["Authorization"], "[redacted]");
        assert_eq!(redacted["x-api-key"], "[redacted]");
        assert_eq!(redacted["X-Goog-Api-Key"], "[redacted]");
        assert_eq!(redacted["nested"]["api_key"], "[redacted]");
        assert_eq!(redacted["nested"]["apikey"], "[redacted]");
        assert_eq!(redacted["nested"]["Token"], "[redacted]");
        assert_eq!(redacted["nested"]["SECRET"], "[redacted]");
        assert_eq!(redacted["nested"]["password"], "[redacted]");
        assert_eq!(redacted["nested"]["messages"][0]["content"], "[redacted]");
        assert_eq!(redacted["nested"]["messages"][1]["content"], "[redacted]");
        assert_eq!(
            redacted["nested"]["messages"][2]["content"],
            "harmless prompt text"
        );
    }

    #[test]
    fn redact_error_body_scrubs_secrets_and_truncates_utf8_boundary() {
        let json_secret = r#"{"error":{"api_key":"leak-me","message":"bad sk-abc12345678"}}"#;
        let out = redact_error_body(json_secret);
        let parsed: Value = serde_json::from_str(&out).expect("valid json");
        assert_eq!(parsed["error"]["api_key"], "[redacted]");
        assert_eq!(parsed["error"]["message"], "[redacted]");

        assert_eq!(redact_error_body("Authorization: Bearer abc"), "[redacted]");
        assert_eq!(redact_str("task-1024 failed: disk-full ask-me"), "task-1024 failed: disk-full ask-me");
        assert_eq!(redact_str("bad key sk-12345678 here"), "[redacted]");
        assert_eq!(redact_str("prefixsk-1234567890"), "prefixsk-1234567890");
        assert_eq!(redact_str("sk-short"), "sk-short");
        assert_eq!(redact_str("unbearer test"), "unbearer test");

        let mut big = String::new();
        for _ in 0..5000 {
            big.push('中');
        }
        let truncated = redact_error_body(&big);
        assert!(truncated.len() <= MAX_ERROR_BODY_BYTES);
        assert!(truncated.chars().all(|c| c == '中'));
    }

    #[test]
    fn protocol_subdir_and_provider_sanitization_match_contract() {
        assert_eq!(protocol_subdir("openai-chat"), "openai-chat-completions");
        assert_eq!(protocol_subdir("openai-responses"), "openai-responses");
        assert_eq!(protocol_subdir("anthropic-messages"), "anthropic-messages");
        assert_eq!(protocol_subdir("gemini-chat"), "gemini-generate-content");
        assert_eq!(protocol_subdir("other"), "unknown");

        assert_eq!(sanitize_provider_segment("my/bad:prov name"), "my_bad_prov_name");
        assert_eq!(sanitize_provider_segment("valid_prov-01"), "valid_prov-01");
        assert_eq!(sanitize_provider_segment("///.."), "unknown");
    }

    #[test]
    fn capture_honors_env_override_writes_private_json_and_leaves_no_tmp() {
        let _guard = ENV_LOCK.lock().expect("env lock");
        let dir = temp_test_dir("env");
        let prev = std::env::var_os(SAMPLES_DIR_ENV);
        std::env::set_var(SAMPLES_DIR_ENV, &dir);

        let req = json!({
            "model": "gpt-test",
            "api_key": "must-not-leak",
            "messages": [{ "role": "user", "content": "Bearer leaked-token" }]
        });
        capture_failed_sample(&FailedSample {
            req_seq: 42,
            port: 4444,
            entry_protocol: "openai-chat",
            target_provider: "bad/prov",
            target_model: "gpt-test",
            status: 500,
            error_hint: "boom sk-secret-123456",
            request: &req,
            error_body: r#"{"error":{"message":"failed sk-hidden-123456"}}"#,
        });

        match prev {
            Some(v) => std::env::set_var(SAMPLES_DIR_ENV, v),
            None => std::env::remove_var(SAMPLES_DIR_ENV),
        }

        let proto_dir = dir.join("openai-chat-completions");
        let entries: Vec<_> = fs::read_dir(&proto_dir)
            .expect("read proto dir")
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1);
        let path = entries[0].path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("bad_prov_500_req42_"), "name={name}");
        assert!(name.ends_with(".json"), "name={name}");
        assert!(!name.contains(".tmp"), "name={name}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let saved: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).expect("parse sample json");
        assert_eq!(saved["req_seq"], 42);
        assert_eq!(saved["port"], 4444);
        assert_eq!(saved["entry_protocol"], "openai-chat");
        assert_eq!(saved["target_provider"], "bad/prov");
        assert_eq!(saved["target_model"], "gpt-test");
        assert_eq!(saved["status"], 500);
        assert_eq!(saved["error_hint"], "[redacted]");
        assert_eq!(saved["request"]["api_key"], "[redacted]");
        assert_eq!(saved["request"]["messages"][0]["content"], "[redacted]");
        assert!(!saved["error_body"].as_str().unwrap().contains("sk-hidden"));

        cleanup_dir(&dir);
    }

    #[test]
    fn write_sample_enforces_retention_cap_and_preserves_other_entries() {
        let dir = temp_test_dir("retention");
        let proto_dir = dir.join("anthropic-messages");
        fs::create_dir_all(&proto_dir).expect("create proto dir");
        let keep_txt = proto_dir.join("notes.txt");
        fs::write(&keep_txt, "keep").expect("write notes.txt");
        let keep_subdir = proto_dir.join("nested");
        fs::create_dir_all(&keep_subdir).expect("create nested dir");

        let req = json!({ "model": "claude-test" });
        for seq in 1..=5u64 {
            write_sample_to_root(
                &dir,
                &FailedSample {
                    req_seq: seq,
                    port: 4444,
                    entry_protocol: "anthropic-messages",
                    target_provider: "prov-a",
                    target_model: "claude-test",
                    status: 502,
                    error_hint: "err",
                    request: &req,
                    error_body: "upstream fail",
                },
                3,
            )
            .expect("write sample");
        }

        let mut json_names: Vec<String> = Vec::new();
        for entry in fs::read_dir(&proto_dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.ends_with(".tmp"), "leftover tmp file: {name}");
            if name.ends_with(".json") {
                json_names.push(name);
            }
        }
        assert_eq!(json_names.len(), 3);
        assert!(keep_txt.exists());
        assert!(keep_subdir.is_dir());

        cleanup_dir(&dir);
    }
}
