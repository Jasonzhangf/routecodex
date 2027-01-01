#!/usr/bin/env python3
"""M5 protocol depth, continuation, compat parity, SSE fold, and header fixture/verifier."""
import json
import pathlib
import sys


def _base_config(server_port, provider_block, routes_block):
    return f"""version = 2
{provider_block}
[servers.main]
enabled = true
bind = "127.0.0.1"
port = {server_port}
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]
{routes_block}
"""


def write_m5_configs(out_dir_str, server_port, mock_port):
    root = pathlib.Path(out_dir_str)
    root.mkdir(parents=True, exist_ok=True)

    # 1. Main M5 config: p1 (custom headers + reserved header probes) -> p2 failover
    (root / "m5-main.toml").write_text(
        _base_config(
            server_port,
            f"""[providers.p1]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p1/v1"
models = ["m1"]
[providers.p1.headers]
"X-V4-Custom" = "m5-header-ok"
"Content-Type" = "text/plain"
"Authorization" = "Bearer evil-override"
[providers.p1.auth]
type = "api_key"
[[providers.p1.auth.entries]]
alias = "k1"
api_key = "sk-mock-p1"
[providers.p2]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p2/v1"
models = ["m1"]
[providers.p2.auth]
type = "api_key"
[[providers.p2.auth.entries]]
alias = "k2"
api_key = "sk-mock-p2" """,
            """[servers.main.routes.default]
tiers = [[{ provider = "p1", model = "m1" }], [{ provider = "p2", model = "m1" }]]""",
        ),
        encoding="utf-8",
    )

    # 2. Non-vision fallback config: explicit supportsVision = false
    (root / "m5-novision.toml").write_text(
        _base_config(
            server_port,
            f"""[providers.p_nv]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p_nv/v1"
[providers.p_nv.models.m1]
supportsVision = false
[providers.p_nv.auth]
type = "api_key"
api_key = "sk-mock-nv" """,
            """[servers.main.routes.default]
tiers = [[{ provider = "p_nv", model = "m1" }]]""",
        ),
        encoding="utf-8",
    )

    # 3. Compat namespace restore config: chat:opencode-zen-tcm
    (root / "m5-compat.toml").write_text(
        _base_config(
            server_port,
            f"""[providers.p_compat]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{mock_port}/p_compat/v1"
models = ["m1"]
compat_profile = "chat:opencode-zen-tcm"
[providers.p_compat.auth]
type = "api_key"
api_key = "sk-mock-compat" """,
            """[servers.main.routes.default]
tiers = [[{ provider = "p_compat", model = "m1" }]]""",
        ),
        encoding="utf-8",
    )

    # 4. Upstream SSE folding configs for Responses, Anthropic, and Gemini
    for name, proto, path_suffix in (
        ("resp", "openai-responses", "p_resp/v1"),
        ("ant", "anthropic-messages", "p_ant/v1"),
        ("gem", "gemini-chat", "p_gem/v1beta"),
    ):
        (root / f"m5-sse-{name}.toml").write_text(
            _base_config(
                server_port,
                f"""[providers.p_{name}]
protocol = "{proto}"
base_url = "http://127.0.0.1:{mock_port}/{path_suffix}"
models = ["m1"]
[providers.p_{name}.auth]
type = "api_key"
api_key = "sk-mock-{name}" """,
                f"""[servers.main.routes.default]
tiers = [[{{ provider = "p_{name}", model = "m1" }}]]""",
            ),
            encoding="utf-8",
        )


def verify_m5(ev_dir_str, mock_log_str):
    ev = pathlib.Path(ev_dir_str)
    reqs = [
        json.loads(line)
        for line in pathlib.Path(mock_log_str).read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]

    # 1. reasoning-only HTTP 200 -> Empty502 failover + reasoning+text passthrough
    assert (ev / "m5-reasoning-only.meta").read_text(encoding="utf-8").startswith("200")
    assert "REASONING_FAILOVER_OK" in (ev / "m5-reasoning-only.body").read_text(encoding="utf-8")
    ro_reqs = [r for r in reqs if "SCENARIO_REASONING_ONLY" in r["prompt"]]
    assert [r["provider"] for r in ro_reqs] == ["p1", "p2"], ro_reqs

    assert (ev / "m5-reasoning-text.meta").read_text(encoding="utf-8").startswith("200")
    rt = json.loads((ev / "m5-reasoning-text.body").read_text(encoding="utf-8"))
    msg = rt["choices"][0]["message"]
    assert msg.get("content") == "ANSWER_WITH_REASONING", rt
    assert msg.get("reasoning_content") == "THINK_VISIBLE", rt

    # 2. previous_response_id 2-turn Relay continuation
    assert (ev / "m5-cont-1.meta").read_text(encoding="utf-8").startswith("200")
    c1 = json.loads((ev / "m5-cont-1.body").read_text(encoding="utf-8"))
    assert c1.get("id") == "resp-cont-1", c1
    assert (ev / "m5-cont-2.meta").read_text(encoding="utf-8").startswith("200")
    cont2_reqs = [r for r in reqs if "SCENARIO_CONT_TURN2" in r["prompt"]]
    assert cont2_reqs, "missing SCENARIO_CONT_TURN2 in mock log"
    cont2_dump = json.dumps(cont2_reqs[-1]["body"])
    assert "SCENARIO_CONT_TURN1" in cont2_dump and "CONT_TURN1_REPLY" in cont2_dump, cont2_reqs[-1]["body"]

    # 3. custom provider headers forwarded without clobbering content-type or authorization
    assert (ev / "m5-header.meta").read_text(encoding="utf-8").startswith("200")
    hdr_reqs = [r for r in reqs if "SCENARIO_M5_HEADER" in r["prompt"]]
    assert len(hdr_reqs) == 1, hdr_reqs
    assert hdr_reqs[0]["x_v4_custom"] == "m5-header-ok", hdr_reqs[0]
    assert "application/json" in hdr_reqs[0]["content_type"].lower(), hdr_reqs[0]
    assert hdr_reqs[0]["auth"] == "Bearer sk-mock-p1", hdr_reqs[0]

    # 4. non-vision fallback rewrites historical image to [historical image omitted]
    assert (ev / "m5-nonvision.meta").read_text(encoding="utf-8").startswith("200")
    nv_reqs = [r for r in reqs if "SCENARIO_NONVISION_IMG" in r["prompt"]]
    assert nv_reqs, "missing SCENARIO_NONVISION_IMG in mock log"
    nv_dump = json.dumps(nv_reqs[-1]["body"])
    assert "[historical image omitted]" in nv_dump and "image_url" not in nv_dump, nv_reqs[-1]["body"]

    # 5. production compat profile + bidirectional namespace restoration
    assert (ev / "m5-compat-tool.meta").read_text(encoding="utf-8").startswith("200")
    ct = json.loads((ev / "m5-compat-tool.body").read_text(encoding="utf-8"))
    assert ct["choices"][0]["message"]["tool_calls"][0]["function"]["name"] == "ns.tool_alpha", ct
    ct_reqs = [r for r in reqs if "SCENARIO_COMPAT_TOOL" in r["prompt"]]
    assert ct_reqs, "missing SCENARIO_COMPAT_TOOL"
    ct_body = ct_reqs[-1]["body"]
    assert "parallel_tool_calls" not in ct_body and "max_completion_tokens" not in ct_body and ct_body.get("max_tokens") == 77, ct_body

    # 6. upstream Responses, Anthropic, and Gemini SSE folding
    for tag, expected_text, expected_reason in (
        ("resp", "R_FOLD_OK", "R_THINK"),
        ("ant", "A_FOLD_OK", "A_THINK"),
        ("gem", "G_FOLD_OK", "G_THINK"),
    ):
        assert (ev / f"m5-sse-{tag}.meta").read_text(encoding="utf-8").startswith("200"), tag
        body = json.loads((ev / f"m5-sse-{tag}.body").read_text(encoding="utf-8"))
        m = body["choices"][0]["message"]
        assert m.get("content") == expected_text, (tag, body)
        assert m.get("reasoning_content") == expected_reason, (tag, body)


def main():
    cmd = sys.argv[1]
    if cmd == "write":
        write_m5_configs(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
    elif cmd == "verify":
        verify_m5(sys.argv[2], sys.argv[3])
    else:
        raise SystemExit(f"unknown command: {cmd}")


if __name__ == "__main__":
    main()
