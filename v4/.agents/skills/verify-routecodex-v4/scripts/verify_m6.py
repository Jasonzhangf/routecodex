#!/usr/bin/env python3
"""M6 production cutover fixture generator and evidence verifier for verify-routecodex-v4."""
import json
import pathlib
import re
import sys


def _expected_v4_version():
    manifest = pathlib.Path(__file__).resolve().parents[4] / "skeleton/v4-runtime/Cargo.toml"
    match = re.search(r'^version\s*=\s*"([^"]+)"', manifest.read_text(encoding="utf-8"), re.M)
    assert match, f"version not found in {manifest}"
    return match.group(1)


def write_m6_config(out_dir_str, port_a, port_b, port_c, mock_port):
    root = pathlib.Path(out_dir_str)
    root.mkdir(parents=True, exist_ok=True)
    cfg = f"""version = 2

[providers.p1]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p1/v1"
models = ["m1"]
[providers.p1.responses]
streaming = "client"
[providers.p1.auth]
type = "api_key"
api_key = "sk-m6-p1"

[providers.p2]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p2/v1"
models = ["m1"]
[providers.p2.responses]
streaming = "client"
[providers.p2.auth]
type = "api_key"
api_key = "sk-m6-p2"

[providers.p_resp_stream]
protocol = "openai-responses"
base_url = "http://127.0.0.1:{mock_port}/p_resp_stream/v1"
models = ["m-resp"]
[providers.p_resp_stream.responses]
streaming = "always"
[providers.p_resp_stream.auth]
type = "api_key"
api_key = "sk-m6-resp"

[providers.p_ant_auth]
protocol = "anthropic-messages"
base_url = "http://127.0.0.1:{mock_port}/p_ant_auth/v1"
models = ["m-ant"]
[providers.p_ant_auth.auth]
type = "api_key"
api_key = "sk-m6-ant-secret"

[providers.p_gem_auth]
protocol = "gemini-chat"
base_url = "http://127.0.0.1:{mock_port}/p_gem_auth/v1beta"
models = ["m-gem"]
[providers.p_gem_auth.auth]
type = "api_key"
api_key = "sk-m6-gem-secret"

[providers.p_img_gen]
protocol = "openai-images"
base_url = "http://127.0.0.1:{mock_port}/p_img_gen/v1"
models = ["gpt-image-1"]
[providers.p_img_gen.auth]
type = "api_key"
api_key = "sk-m6-img-secret"

[providers.p_default]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p_default/v1"
models = ["m1"]
[providers.p_default.auth]
type = "api_key"
api_key = "sk-m6-default"

[providers.p_main]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p_main/v1"
models = ["m1"]
[providers.p_main.auth]
type = "api_key"
api_key = "sk-m6-main"

[servers.srv_a]
enabled = true
bind = "127.0.0.1"
port = {port_a}
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat", "openai-images"]
expose_models = ["model-a1", "model-a2"]
turn_route_split = false
[servers.srv_a.routes.default]
tiers = [
  [{{ provider = "p1", model = "m1" }}],
  [{{ provider = "p2", model = "m1" }}],
]
[servers.srv_a.routes.image]
tiers = [[{{ provider = "p_img_gen", model = "gpt-image-1" }}]]

[servers.srv_b]
enabled = true
bind = "127.0.0.1"
port = {port_b}
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]
expose_models = ["model-b1"]
turn_route_split = true
[servers.srv_b.routes.default]
tiers = [[{{ provider = "p_default", model = "m1" }}]]
[servers.srv_b.routes.main]
tiers = [[{{ provider = "p_main", model = "m1" }}]]

[servers.srv_canary]
enabled = false
bind = "127.0.0.1"
port = {port_c}
endpoints = ["openai-chat", "openai-responses"]
expose_models = ["canary-only"]
turn_route_split = false
[servers.srv_canary.routes.default]
tiers = [[{{ provider = "p1", model = "m1" }}]]
"""
    (root / "m6-multi.toml").write_text(cfg, encoding="utf-8")

    (root / "m7-strip.toml").write_text(
        f"""version = 2
[providers.p_strip]
protocol = "openai-responses"
base_url = "http://127.0.0.1:{mock_port}/p_strip/v1"
models = ["m-strip"]
compat_profile = "responses:xingchiapi-agent-message"
[providers.p_strip.auth]
type = "api_key"
api_key = "sk-m7-strip"
[servers.single]
enabled = true
bind = "127.0.0.1"
port = {port_a}
endpoints = ["openai-responses"]
[servers.single.routes.default]
tiers = [[{{ provider = "p_strip", model = "m-strip" }}]]
""",
        encoding="utf-8",
    )

    (root / "m7-keys.toml").write_text(
        f"""version = 2
[providers.p_keys]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p_keys/v1"
models = ["m1"]
[providers.p_keys.auth]
type = "api_key"
[[providers.p_keys.auth.entries]]
alias = "k1"
api_key = "sk-m7-bad"
[[providers.p_keys.auth.entries]]
alias = "k2"
api_key = "sk-m7-good"
[servers.single]
enabled = true
bind = "127.0.0.1"
port = {port_a}
endpoints = ["openai-chat"]
[servers.single.routes.default]
tiers = [[{{ provider = "p_keys", model = "m1" }}]]
""",
        encoding="utf-8",
    )

    # Single-purpose configs for Direct Responses stream, Anthropic auth, and Gemini auth
    for tag, proto, suffix, model, key in (
        ("resp", "openai-responses", "p_resp_stream/v1", "m-resp", "sk-m6-resp"),
        ("ant", "anthropic-messages", "p_ant_auth/v1", "m-ant", "sk-m6-ant-secret"),
        ("gem", "gemini-chat", "p_gem_auth/v1beta", "m-gem", "sk-m6-gem-secret"),
    ):
        extra = '\n[providers.p.responses]\nstreaming = "always"' if tag == "resp" else ""
        (root / f"m6-{tag}.toml").write_text(
            f"""version = 2
[providers.p]
protocol = "{proto}"
base_url = "http://127.0.0.1:{mock_port}/{suffix}"
models = ["{model}"]{extra}
[providers.p.auth]
type = "api_key"
api_key = "{key}"
[servers.single]
enabled = true
bind = "127.0.0.1"
port = {port_a}
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]
[servers.single.routes.default]
tiers = [[{{ provider = "p", model = "{model}" }}]]
""",
            encoding="utf-8",
        )


def verify_m6(ev_dir_str, mock_log_str, port_a, port_b, port_c):
    ev = pathlib.Path(ev_dir_str)
    reqs = [
        json.loads(line)
        for line in pathlib.Path(mock_log_str).read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]

    # 1. Multi-port detached start, health gen 1 -> restart gen 2, status, stop
    expected_ver = _expected_v4_version()
    ha1 = json.loads((ev / "m6-health-a-g1.body").read_text(encoding="utf-8"))
    hb1 = json.loads((ev / "m6-health-b-g1.body").read_text(encoding="utf-8"))
    assert ha1["version"] == expected_ver and ha1["generation"] == 1 and ha1["server_id"] == "srv_a" and ha1["port"] == port_a, ha1
    assert hb1["version"] == expected_ver and hb1["generation"] == 1 and hb1["server_id"] == "srv_b" and hb1["port"] == port_b, hb1
    assert ha1["supervisor_pid"] == hb1["supervisor_pid"] and ha1["supervisor_pid"] > 0

    st = json.loads((ev / "m6-status.stdout").read_text(encoding="utf-8"))
    assert st["alive"] is True and st["generation"] == 1 and len(st.get("listeners", [])) == 2, st

    ha2 = json.loads((ev / "m6-health-a-g2.body").read_text(encoding="utf-8"))
    hb2 = json.loads((ev / "m6-health-b-g2.body").read_text(encoding="utf-8"))
    assert ha2["generation"] == 2 and hb2["generation"] == 2 and ha2["supervisor_pid"] == ha1["supervisor_pid"], (ha2, hb2)

    # 2. GET /v1/models reflects per-server expose_models
    ma = json.loads((ev / "m6-models-a.body").read_text(encoding="utf-8"))
    mb = json.loads((ev / "m6-models-b.body").read_text(encoding="utf-8"))
    assert ma["object"] == "list" and [d["id"] for d in ma["data"]] == ["model-a1", "model-a2"], ma
    assert mb["object"] == "list" and [d["id"] for d in mb["data"]] == ["model-b1"], mb

    # 3. POST /v1/images/generations forwarded to OpenAiImages pool
    assert (ev / "m6-images.meta").read_text(encoding="utf-8").startswith("200")
    img_body = json.loads((ev / "m6-images.body").read_text(encoding="utf-8"))
    assert img_body["data"][0]["url"] == "https://example.invalid/m6-mock.png", img_body
    img_reqs = [r for r in reqs if r["path"].endswith("/images/generations")]
    assert img_reqs and img_reqs[-1]["provider"] == "p_img_gen", img_reqs

    # 4. turn_route_split = true prefers main (p_main) over default (p_default)
    assert (ev / "m6-split.meta").read_text(encoding="utf-8").startswith("200")
    assert "SPLIT_MAIN_OK" in (ev / "m6-split.body").read_text(encoding="utf-8")
    split_reqs = [r for r in reqs if "SCENARIO_SPLIT_MAIN" in r["prompt"]]
    assert len(split_reqs) == 1 and split_reqs[0]["provider"] == "p_main", split_reqs

    # 5. Direct Chat incremental SSE + empty SSE Empty502 failover
    assert (ev / "m6-stream-chat.meta").read_text(encoding="utf-8").startswith("200")
    chat_sse = (ev / "m6-stream-chat.body").read_text(encoding="utf-8")
    assert "INC_C" in chat_sse and "INC_D" in chat_sse and "data: [DONE]" in chat_sse, chat_sse
    sc_reqs = [r for r in reqs if "SCENARIO_STREAM_CHAT" in r["prompt"]]
    assert sc_reqs and sc_reqs[-1]["body"].get("stream") is True, sc_reqs

    assert (ev / "m6-stream-empty.meta").read_text(encoding="utf-8").startswith("200")
    empty_sse = (ev / "m6-stream-empty.body").read_text(encoding="utf-8")
    assert "EMPTY_SSE_FAILOVER_OK" in empty_sse, empty_sse
    se_reqs = [r for r in reqs if "SCENARIO_STREAM_EMPTY_SSE" in r["prompt"]]
    assert [r["provider"] for r in se_reqs] == ["p1", "p2"], se_reqs

    # 6. Direct Responses incremental SSE passthrough
    assert (ev / "m6-stream-resp.meta").read_text(encoding="utf-8").startswith("200")
    resp_sse = (ev / "m6-stream-resp.body").read_text(encoding="utf-8")
    assert "INC_A" in resp_sse and "INC_B" in resp_sse and "response.completed" in resp_sse, resp_sse
    sr_reqs = [r for r in reqs if "SCENARIO_STREAM_RESP" in r["prompt"]]
    assert sr_reqs and sr_reqs[-1]["body"].get("stream") is True, sr_reqs

    # 7. Anthropic x-api-key + anthropic-version and Gemini x-goog-api-key
    assert (ev / "m6-ant-auth.meta").read_text(encoding="utf-8").startswith("200")
    ant_reqs = [r for r in reqs if "SCENARIO_ANTHROPIC_AUTH" in r["prompt"]]
    assert ant_reqs, "missing SCENARIO_ANTHROPIC_AUTH"
    assert ant_reqs[-1]["x_api_key"] == "sk-m6-ant-secret", ant_reqs[-1]
    assert ant_reqs[-1]["anthropic_version"] == "2023-06-01", ant_reqs[-1]

    assert (ev / "m6-gem-auth.meta").read_text(encoding="utf-8").startswith("200")
    gem_reqs = [r for r in reqs if "SCENARIO_GEMINI_AUTH" in r["prompt"]]
    assert gem_reqs, "missing SCENARIO_GEMINI_AUTH"
    assert gem_reqs[-1]["x_goog_api_key"] == "sk-m6-gem-secret", gem_reqs[-1]

    # 8. watch defaults to V3-aligned 3-column ANSI colored output; --no-color strips ANSI; --json emits raw JSONL
    watch_out = (ev / "m6-watch.stdout").read_text(encoding="utf-8")
    assert "[RouteCodexV4] Watching daemon log=" in watch_out, f"missing watch header:\n{watch_out}"
    assert "\x1b[" in watch_out, f"expected ANSI color codes in default watch output:\n{watch_out!r}"
    assert "▶" in watch_out and "✅" in watch_out and "elapsedMs=" in watch_out, (
        f"missing V3-style watch markers:\n{watch_out}"
    )
    watch_nocolor_out = (ev / "m6-watch-nocolor.stdout").read_text(encoding="utf-8")
    assert "\x1b[" not in watch_nocolor_out, (
        f"unexpected ANSI escape in --no-color output:\n{watch_nocolor_out!r}"
    )
    assert "][" in watch_nocolor_out and "elapsedMs=" in watch_nocolor_out, (
        f"missing 3-column prefix in --no-color output:\n{watch_nocolor_out}"
    )
    watch_json_out = (ev / "m6-watch-json.stdout").read_text(encoding="utf-8")
    json_lines = []
    for line in watch_json_out.splitlines():
        line = line.strip()
        if line.startswith("{") and line.endswith("}"):
            try:
                obj = json.loads(line)
                if "entry_protocol" in obj and "latency_ms" in obj:
                    json_lines.append(obj)
            except json.JSONDecodeError:
                pass
    assert json_lines, f"no structured access log found in watch --json output:\n{watch_json_out}"
    assert any(obj.get("event") == "route_selected" and obj.get("req_seq") for obj in json_lines), (
        f"missing M8 route_selected event with req_seq:\n{watch_json_out}"
    )
    assert any(obj.get("event") == "completed" and obj.get("req_seq") for obj in json_lines), (
        f"missing M8 completed event with req_seq:\n{watch_json_out}"
    )
    for secret in ("sk-m6-p1", "sk-m6-p2", "sk-m6-ant-secret", "sk-m6-gem-secret", "sk-m6-img-secret"):
        assert secret not in watch_out, f"secret leaked into formatted watch output: {secret}"
        assert secret not in watch_nocolor_out, f"secret leaked into --no-color watch output: {secret}"
        assert secret not in watch_json_out, f"secret leaked into watch --json output: {secret}"

    # 9. M7: --port single-port filter on disabled srv_canary persists across restart
    hc1 = json.loads((ev / "m7-canary-health-g1.body").read_text(encoding="utf-8"))
    hc2 = json.loads((ev / "m7-canary-health-g2.body").read_text(encoding="utf-8"))
    cst = json.loads((ev / "m7-canary-status.stdout").read_text(encoding="utf-8"))
    assert hc1["version"] == expected_ver and hc1["server_id"] == "srv_canary" and hc1["port"] == port_c and hc1["generation"] == 1, hc1
    assert hc2["version"] == expected_ver and hc2["server_id"] == "srv_canary" and hc2["port"] == port_c and hc2["generation"] == 2, hc2
    assert hc2["supervisor_pid"] == hc1["supervisor_pid"], (hc1, hc2)
    assert len(cst.get("listeners", [])) == 1 and cst["listeners"][0]["server_id"] == "srv_canary", cst

    # 10. M7: Responses encrypted_content stripping + nested function tools normalization
    assert (ev / "m7-strip.meta").read_text(encoding="utf-8").startswith("200")
    strip_reqs = [r for r in reqs if r["provider"] == "p_strip"]
    assert strip_reqs, "missing p_strip request"
    sbody = strip_reqs[-1]["body"]
    r_items = [it for it in sbody.get("input", []) if it.get("type") == "reasoning"]
    assert r_items and "encrypted_content" not in r_items[0], sbody
    am_items = [it for it in sbody.get("input", []) if it.get("type") == "agent_message"]
    assert am_items and all(p.get("type") != "encrypted_content" for p in am_items[0].get("content", [])), sbody
    tools = sbody.get("tools", [])
    assert tools and tools[0].get("name") == "nested_fn" and "function" not in tools[0], sbody

    # 11. M7: key-level 401 sibling failover + cooldown skips bad key on next turn
    assert (ev / "m7-key401-1.meta").read_text(encoding="utf-8").startswith("200")
    assert "KEY401_SIBLING_OK" in (ev / "m7-key401-1.body").read_text(encoding="utf-8")
    assert (ev / "m7-key401-2.meta").read_text(encoding="utf-8").startswith("200")
    assert "KEY401_SIBLING_OK" in (ev / "m7-key401-2.body").read_text(encoding="utf-8")
    k_reqs = [r for r in reqs if "SCENARIO_M7_KEY401" in r["prompt"]]
    assert [r["auth"] for r in k_reqs] == ["Bearer sk-m7-bad", "Bearer sk-m7-good", "Bearer sk-m7-good"], k_reqs


def main():
    cmd = sys.argv[1]
    if cmd == "write":
        write_m6_config(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6]))
    elif cmd == "verify":
        verify_m6(sys.argv[2], sys.argv[3], int(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6]))
    else:
        raise SystemExit(f"unknown command: {cmd}")


if __name__ == "__main__":
    main()
