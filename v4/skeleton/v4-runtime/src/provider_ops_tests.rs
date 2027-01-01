// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use v4_config::load_config_manifest;

    struct TempConfigDir {
        dir: PathBuf,
    }

    impl TempConfigDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "rccv4-provider-ops-{label}-{}",
                Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(dir.join("provider/alpha")).expect("create temp dirs");
            Self { dir }
        }

        fn config_path(&self) -> PathBuf {
            self.dir.join("config.toml")
        }

        fn provider_path(&self, id: &str) -> PathBuf {
            self.dir.join("provider").join(id).join(PROVIDER_FILE_NAME)
        }
    }

    impl Drop for TempConfigDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn write_fixture(tmp: &TempConfigDir, base_url: &str) {
        let root_toml = r#"
version = 2
[servers.local]
enabled = true
bind = "127.0.0.1"
port = 15556
endpoints = ["openai-chat"]
[servers.local.routes.default]
tiers = [[{ provider = "alpha", model = "m1" }]]
"#;
        let provider_toml = format!(
            r#"version = 2
provider_id = "alpha"
[provider]
protocol = "openai-chat"
base_url = "{base_url}"
models = ["m1"]
timeout = 5000
[provider.auth]
type = "api_key"
[[provider.auth.entries]]
alias = "primary"
api_key = "custom-super-secret-xyz"
"#
        );
        std::fs::write(tmp.config_path(), root_toml).expect("write root config");
        std::fs::write(tmp.provider_path("alpha"), provider_toml).expect("write provider config");
    }

    #[test]
    fn path_traversal_ids_are_rejected() {
        let tmp = TempConfigDir::new("traversal");
        write_fixture(&tmp, "http://127.0.0.1:9");
        let manifest = load_config_manifest(&tmp.config_path()).expect("manifest");
        let health = HealthStore::new();
        let slots = SlotStore::new();

        for bad in ["../alpha", "alpha/../../etc", "..", ".", "a\\b", "a b", ""] {
            let (st_get, _) = get_provider_detail(
                &manifest,
                &health,
                &slots,
                Some(&tmp.config_path()),
                bad,
            );
            assert_eq!(st_get, StatusCode::BAD_REQUEST, "bad id={bad:?}");

            let (st_put, _) = save_provider_toml(
                &health,
                &slots,
                Some(&tmp.config_path()),
                bad,
                &json!({ "toml": "" }),
            );
            assert_eq!(st_put, StatusCode::BAD_REQUEST, "bad id={bad:?}");
        }
    }

    #[test]
    fn get_masks_inline_api_keys_and_never_leaks_secret_or_host_path() {
        let tmp = TempConfigDir::new("mask");
        write_fixture(&tmp, "http://127.0.0.1:9");
        let manifest = load_config_manifest(&tmp.config_path()).expect("manifest");
        let health = HealthStore::new();
        let slots = SlotStore::new();

        let (status, body) = get_provider_detail(
            &manifest,
            &health,
            &slots,
            Some(&tmp.config_path()),
            "alpha",
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["editable"], true);
        assert_eq!(body["file_name"], "config.v2.toml");
        let serialized = body.to_string();
        assert!(!serialized.contains("custom-super-secret-xyz"), "secret leaked");
        assert!(!serialized.contains(tmp.dir.to_str().unwrap()), "host path leaked");
        assert!(body["toml"].as_str().unwrap().contains("api_key = \"***\""));

        let inline = r#"{ alias = "a", api_key = "sk-inline-1" }, { alias = "b", apiKey = 'sk-inline-2' }"#;
        let masked = mask_inline_api_keys(inline);
        assert!(!masked.contains("sk-inline-1"));
        assert!(!masked.contains("sk-inline-2"));
        assert!(masked.contains("api_key = \"***\""));
        assert!(masked.contains("apiKey = '***'"));
    }

    #[test]
    fn put_rejects_invalid_toml_and_unmatched_placeholder_without_touching_disk() {
        let tmp = TempConfigDir::new("invalid-put");
        write_fixture(&tmp, "http://127.0.0.1:9");
        let original = std::fs::read_to_string(tmp.provider_path("alpha")).expect("read");
        let health = HealthStore::new();
        let slots = SlotStore::new();

        let (status, err_body) = save_provider_toml(
            &health,
            &slots,
            Some(&tmp.config_path()),
            "alpha",
            &json!({ "toml": "version = [broken" }),
        );
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(err_body["ok"], false);
        assert_eq!(
            std::fs::read_to_string(tmp.provider_path("alpha")).expect("read"),
            original
        );

        let unmatched = original.replace("alias = \"primary\"", "alias = \"renamed\"").replace("custom-super-secret-xyz", "***");
        let (st2, err2) = save_provider_toml(
            &health,
            &slots,
            Some(&tmp.config_path()),
            "alpha",
            &json!({ "toml": unmatched }),
        );
        assert_eq!(st2, StatusCode::BAD_REQUEST);
        assert_eq!(err2["error"], "API_KEY_PLACEHOLDER_ERROR");
        assert_eq!(
            std::fs::read_to_string(tmp.provider_path("alpha")).expect("read"),
            original
        );
    }

    #[test]
    fn put_restores_masked_key_creates_backup_and_saves_atomically() {
        let tmp = TempConfigDir::new("valid-put");
        write_fixture(&tmp, "http://127.0.0.1:9");
        let health = HealthStore::new();
        let slots = SlotStore::new();

        let manifest = load_config_manifest(&tmp.config_path()).expect("manifest");
        let (_, detail) = get_provider_detail(
            &manifest,
            &health,
            &slots,
            Some(&tmp.config_path()),
            "alpha",
        );
        let edited_toml = detail["toml"]
            .as_str()
            .expect("toml")
            .replace("timeout = 5000", "timeout = 9000");

        let (status, saved) = save_provider_toml(
            &health,
            &slots,
            Some(&tmp.config_path()),
            "alpha",
            &json!({ "toml": edited_toml }),
        );
        assert_eq!(status, StatusCode::OK, "saved={saved}");
        assert_eq!(saved["ok"], true);
        assert_eq!(saved["restart_required"], true);
        assert_eq!(saved["summary"]["timeout_ms"], 9000);

        let backup_name = saved["backup"].as_str().expect("backup name");
        assert!(backup_name.starts_with("config.v2.toml.bak-"));
        let backup_path = tmp.dir.join("provider/alpha").join(backup_name);
        assert!(backup_path.is_file());
        assert!(std::fs::read_to_string(&backup_path)
            .expect("backup read")
            .contains("timeout = 5000"));

        let on_disk = std::fs::read_to_string(tmp.provider_path("alpha")).expect("disk read");
        assert!(on_disk.contains("timeout = 9000"));
        assert!(on_disk.contains("custom-super-secret-xyz"));
        assert!(!on_disk.contains("\"***\""));
    }

    #[tokio::test]
    async fn probe_hits_mock_tcp_server_without_mutating_health_store() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"id":"chatcmpl-1","object":"chat.completion","model":"m1","choices":[{"index":0,"message":{"role":"assistant","content":"OK"},"finish_reason":"stop"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });

        let tmp = TempConfigDir::new("probe");
        write_fixture(&tmp, &format!("http://{addr}/v1"));
        let manifest = load_config_manifest(&tmp.config_path()).expect("manifest");
        let (status, result) = probe_provider(&manifest, "alpha", Some(&json!({ "model": "m1" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["ok"], true, "result={result}");
        assert_eq!(result["status"], 200);
        assert_eq!(result["provider"], "alpha");
        assert_eq!(result["model"], "m1");
        assert_eq!(result["protocol"], "openai-chat");
        assert_eq!(result["reply_preview"], "OK");
        assert!(!result.to_string().contains("custom-super-secret-xyz"));

        // Verify a failing upstream probe scrubs custom non-sk secrets too.
        let err_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let err_addr = err_listener.local_addr().expect("addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = err_listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"error":{"type":"auth_error","message":"rejected custom-super-secret-xyz"}}"#;
                let resp = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        let tmp_err = TempConfigDir::new("probe-err");
        write_fixture(&tmp_err, &format!("http://{err_addr}/v1"));
        let manifest_err = load_config_manifest(&tmp_err.config_path()).expect("manifest");
        let (st_err, res_err) = probe_provider(&manifest_err, "alpha", None).await;
        assert_eq!(st_err, StatusCode::OK);
        assert_eq!(res_err["ok"], false);
        assert_eq!(res_err["status"], 401);
        assert!(!res_err.to_string().contains("custom-super-secret-xyz"));
    }
}
