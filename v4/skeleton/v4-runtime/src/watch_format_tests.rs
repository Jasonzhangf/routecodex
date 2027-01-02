// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn formats_v3_three_column_layout_and_ansi_colors() {
        let start = r#"{"ts":1798789202000,"event":"route_selected","req_seq":42,"server_id":"s4444","port":4444,"entry_protocol":"openai-responses","route_pool":"default","endpoint":"/v1/responses","project":"routecodex","color_key":"sess-1","session_id":"sess-1","target_provider":"xingchiapi","target_model":"gpt-6.1-sol","key_alias":"xingchi102","stream":true,"status":0,"latency_ms":1}"#;
        let ok = r#"{"ts":1798789208714,"event":"completed","req_seq":42,"server_id":"s4444","port":4444,"entry_protocol":"openai-responses","route_pool":"default","endpoint":"/v1/responses","project":"routecodex","color_key":"sess-1","session_id":"sess-1","target_provider":"xingchiapi","target_model":"gpt-6.1-sol","key_alias":"xingchi102","stream":true,"status":200,"latency_ms":6714,"finish_reason":"tool_calls","usage_in":30129,"usage_out":54,"usage_cached":16384,"usage_total":30183}"#;
        let err = r#"{"ts":1798789210000,"event":"failed","req_seq":43,"server_id":"s7777","port":7777,"entry_protocol":"openai-chat","route_pool":"main","endpoint":"/v1/chat/completions","project":"routecodex","session_id":"sess-2","target_provider":"xingchiapi","target_model":"gpt-6.3-astra","key_alias":"xingchi28","stream":false,"status":404,"latency_ms":210,"error_hint":"type=model_not_found message=model not found"}"#;

        let start_plain = format_watch_line(start, false);
        let ok_plain = format_watch_line(ok, false);
        let err_plain = format_watch_line(err, false);

        assert!(!start_plain.contains("\x1b["), "{start_plain}");
        assert!(start_plain.starts_with("[4444:responses          ][routecodex          ][default:xingchiapi[xingchi102].gpt-6.1-sol] "), "{start_plain}");
        assert!(start_plain.contains("route=default target=xingchiapi[xingchi102].gpt-6.1-sol reason=pool:default"), "{start_plain}");
        assert!(start_plain.contains("[sessionID:sess-1] [virtual-router-hit]"), "{start_plain}");

        assert!(ok_plain.contains("status=200 finish_reason=tool_calls elapsedMs=6714.0 reason=pool:default usage_in=30129 usage_out=54 usage_cache=16384/30129(54.4%) usage_total=30183 transport=sse"), "{ok_plain}");
        assert!(ok_plain.contains("[sessionID:sess-1] [response-complete]"), "{ok_plain}");

        let start_time_col = display_width(start_plain.split("[#42]").next().expect("seq"));
        let ok_time_col = display_width(ok_plain.split("[#42]").next().expect("seq"));
        assert_eq!(start_time_col, ok_time_col, "emoji display width misaligned:\n{start_plain}\n{ok_plain}");

        assert!(err_plain.contains("[7777:openai_chat        ][routecodex          ][main:xingchiapi[xingchi28].gpt-6.3-astra]"), "{err_plain}");
        assert!(err_plain.contains("❌ [provider-error]"), "{err_plain}");
        assert!(err_plain.contains("target=xingchiapi[xingchi28].gpt-6.3-astra causeStatus=404 elapsedMs=210.0 message=type=model_not_found message=model not found"), "{err_plain}");

        let start_color = format_watch_line(start, true);
        let ok_color = format_watch_line(ok, true);
        let err_color = format_watch_line(err, true);
        assert!(start_color.contains("\x1b[38;2;") && start_color.contains("\x1b[2;90m"), "{start_color:?}");
        assert!(ok_color.contains("\x1b[38;2;") && ok_color.contains("\x1b[2;90m"), "{ok_color:?}");
        assert!(err_color.contains("\x1b[31m") && err_color.contains("\x1b[97m") && err_color.contains("\x1b[2;90m"), "{err_color:?}");
        assert_eq!(
            resolve_session_color("sess-1"),
            resolve_session_color("sess-1"),
            "session color must be deterministic"
        );
    }

    #[test]
    fn color_policy_defaults_on_and_honors_no_color_flag() {
        assert!(!crate::watch::is_console_color_enabled(true));
        if std::env::var("NO_COLOR").ok().unwrap_or_default().is_empty()
            && std::env::var("FORCE_COLOR").ok().unwrap_or_default() != "0"
            && std::env::var("ROUTECODEX_FORCE_LOG_COLOR").ok().unwrap_or_default().is_empty()
            && std::env::var("RCC_FORCE_LOG_COLOR").ok().unwrap_or_default().is_empty()
        {
            assert!(crate::watch::is_console_color_enabled(false));
        }
    }

    #[test]
    fn formats_legacy_and_supervisor_lines() {
        let legacy = r#"{"entry_protocol":"openai-responses","key_alias":"xingchi28","latency_ms":2907,"port":7777,"server_id":"responses_v3_7777","status":200,"stream":true,"target_model":"gpt-6.1-sol","target_provider":"xingchiapi","ts":1798789177920}"#;
        let out = format_watch_line(legacy, false);
        assert!(out.contains("[7777:responses          ][-                   ][default:xingchiapi[xingchi28].gpt-6.1-sol]"), "{out}");
        assert!(out.contains("status=200 elapsedMs=2907.0 reason=pool:default transport=sse"), "{out}");

        let sup = r#"{"component":"supervisor","detail":{"listeners":[{"bind":"127.0.0.1","port":4444,"server_id":"s4444"},{"bind":"127.0.0.1","port":7777,"server_id":"s7777"}]},"event":"supervisor_starting","generation":2,"supervisor_pid":5592,"ts_ms":1798789606067}"#;
        let out_sup = format_watch_line(sup, false);
        assert!(out_sup.contains("[supervisor]") && out_sup.contains("supervisor_starting gen=2 sup_pid=5592 ports=4444,7777"), "{out_sup}");
        assert!(format_watch_line(sup, true).contains("\x1b[36m[supervisor]\x1b[0m"));
    }
}
