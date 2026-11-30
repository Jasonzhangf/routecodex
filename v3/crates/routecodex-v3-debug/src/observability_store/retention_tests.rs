    use super::*;
    use serde_json::json;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("v3-obs-retention-{label}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn bounded_append_reclaims_old_raw_rows_and_keeps_new_row() {
        let dir = std::env::temp_dir().join(format!(
            "v3-obs-retention-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("records.jsonl");
        let limit = 300;
        for key in ["old", "middle", "recent"] {
            v3_webui_observability_append_row(
                &path,
                &json!({
                    "request_key": key,
                    "event_type": "request.completed",
                    "padding": "x".repeat(70)
                }),
            )
            .unwrap();
        }
        #[cfg(unix)]
        let inode_before = {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(&path).unwrap().ino()
        };
        let new_row = json!({"request_key": "new", "event_type": "request.completed"});
        v3_webui_observability_append_row_with_retention(&path, &new_row, limit).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_ne!(
                inode_before,
                fs::metadata(&path).unwrap().ino(),
                "retention compaction must atomically replace the store path"
            );
        }

        let rows = v3_webui_observability_read_raw_rows(&path).unwrap();
        assert!(rows.len() < 4);
        assert_eq!(
            rows.last()
                .and_then(|row| row.get("request_key"))
                .and_then(Value::as_str),
            Some("new")
        );
        assert!(fs::metadata(&path).unwrap().len() <= limit);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bounded_append_rejects_a_single_row_larger_than_history_limit() {
        let dir = temp_dir("retention-too-large");
        let path = dir.join("records.jsonl");
        let error = v3_webui_observability_append_row_with_retention(
            &path,
            &json!({"request_key": "large", "padding": "x".repeat(400)}),
            100,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            V3WebuiObservabilityStoreError::RecordTooLarge { limit: 100 }
        ));
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bounded_append_rejects_corrupt_history_instead_of_overwriting_it() {
        let dir = temp_dir("retention-corrupt");
        let path = dir.join("records.jsonl");
        let corrupt = format!("{}\n", "not-json".repeat(101));
        fs::write(&path, &corrupt).unwrap();
        let error = v3_webui_observability_append_row_with_retention(
            &path,
            &json!({"request_key": "new"}),
            100,
        )
        .unwrap_err();
        assert!(matches!(error, V3WebuiObservabilityStoreError::Decode(_)));
        assert_eq!(fs::read_to_string(&path).unwrap(), corrupt);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_raw_read_decodes_only_appended_lines_and_holds_back_partial_tail() {
        use std::io::Write;
        let dir = temp_dir("incremental-read");
        let path = dir.join("records.jsonl");
        v3_webui_observability_append_row(&path, &json!({"request_key": "a"})).unwrap();

        let first = v3_webui_observability_read_raw_rows_from(&path, 0, 0).unwrap();
        assert_eq!(first.rows.len(), 1);
        assert_eq!(first.next_line_number, 1);

        // No new bytes: resuming from the returned offset yields no rows.
        let idle = v3_webui_observability_read_raw_rows_from(
            &path,
            first.next_offset,
            first.next_line_number,
        )
        .unwrap();
        assert!(idle.rows.is_empty());
        assert_eq!(idle.next_offset, first.next_offset);

        // A writer's unterminated trailing fragment is left for the next read...
        {
            let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(br#"{"schema_version":1,"row":{"request_key":"b""#)
                .unwrap();
        }
        let partial = v3_webui_observability_read_raw_rows_from(
            &path,
            first.next_offset,
            first.next_line_number,
        )
        .unwrap();
        assert!(partial.rows.is_empty());
        assert_eq!(partial.next_offset, first.next_offset);

        // ...and decoded once the writer terminates it.
        {
            let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(b"}}\n").unwrap();
        }
        let completed = v3_webui_observability_read_raw_rows_from(
            &path,
            partial.next_offset,
            partial.next_line_number,
        )
        .unwrap();
        assert_eq!(completed.rows.len(), 1);
        assert_eq!(
            completed.rows[0].get("request_key").and_then(Value::as_str),
            Some("b")
        );
        let _ = fs::remove_dir_all(&dir);
    }
