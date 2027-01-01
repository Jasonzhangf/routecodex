#!/usr/bin/env python3
"""M6 production cutover fixture generator and evidence verifier for verify-routecodex-v4."""
import json
import pathlib
import sys


def write_m6_config(out_dir_str, port_a, port_b, mock_port):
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
"""
    (root / "m6-multi.toml").write_text(cfg, encoding="utf-8")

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


def verify_m6(ev_dir_str, mock_log_str, port_a, port_b):
    ev = pathlib.Path(ev_dir_str)
    reqs = [
        json.loads(line)
        for line in pathlib.Path(mock_log_str).read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]

    # 1. Multi-port detached start, health gen 1 -> restart gen 2, status, stop
    ha1 = json.loads((ev / "m6-health-a-g1.body").read_text(encoding="utf-8"))
    hb1 = json.loads((ev / "m6-health-b-g1.body").read_text(encoding="utf-8"))
    assert ha1["version"] == "v4-m6" and ha1["generation"] == 1 and ha1["server_id"] == "srv_a" and ha1["port"] == port_a, ha1
    assert hb1["version"] == "v4-m6" and hb1["generation"] == 1 and hb1["server_id"] == "srv_b" and hb1["port"] == port_b, hb1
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

    # 8. watch -n 20 --no-wait shows structured 1-line JSON access log without secrets
    watch_out = (ev / "m6-watch.stdout").read_text(encoding="utf-8")
    json_lines = []
    for line in watch_out.splitlines():
        line = line.strip()
        if line.startswith("{") and line.endswith("}"):
            try:
                obj = json.loads(line)
                if "entry_protocol" in obj and "latency_ms" in obj:
                    json_lines.append(obj)
            except json.JSONDecodeError:
                pass
    assert json_lines, f"no structured access log found in watch output:\n{watch_out}"
    for secret in ("sk-m6-p1", "sk-m6-p2", "sk-m6-ant-secret", "sk-m6-gem-secret", "sk-m6-img-secret"):
        assert secret not in watch_out, f"secret leaked into server.log: {secret}"


def main():
    cmd = sys.argv[1]
    if cmd == "write":
        write_m6_config(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]))
    elif cmd == "verify":
        verify_m6(sys.argv[2], sys.argv[3], int(sys.argv[4]), int(sys.argv[5]))
    else:
        raise SystemExit(f"unknown command: {cmd}")


if __name__ == "__main__":
    main()
