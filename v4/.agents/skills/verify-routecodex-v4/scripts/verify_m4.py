#!/usr/bin/env python3
"""M4 dialect config fixture generator and evidence verifier for verify-routecodex-v4."""
import json
import pathlib
import sys


def write_dialect_config(dialect_dir_str, server_port, mock_port):
    root = pathlib.Path(dialect_dir_str)
    for name in ("p_main", "p_sub", "p_img"):
        (root / "provider" / name).mkdir(parents=True, exist_ok=True)

    (root / "config.toml").write_text(
        f"""version = 2

[servers.main]
enabled = true
bind = "127.0.0.1"
port = {server_port}
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]

[servers.main.routes.main]
tiers = [[{{ use = "p_main.m1", interface = "alt" }}]]

[servers.main.routes.sub]
tiers = [[{{ use = "p_sub.m1" }}]]

[servers.main.routes.image]
tiers = [[{{ use = "p_img.vision-m1" }}]]
""",
        encoding="utf-8",
    )

    (root / "provider" / "p_main" / "config.v2.toml").write_text(
        f"""providerId = "p_main"
version = 2

[provider]
protocol = "openai-chat"
baseURL = "http://127.0.0.1:{mock_port}/p_main/v1"
models = ["m1"]
defaultModel = "m1"

[provider.interfaces.alt]
protocol = "openai-chat"
baseURL = "http://127.0.0.1:{mock_port}/p_main_alt/v1"

[provider.auth]
type = "api_key"
[[provider.auth.entries]]
alias = "k1"
apiKey = "sk-k1"
[[provider.auth.entries]]
alias = "k2"
apiKey = "sk-k2"
""",
        encoding="utf-8",
    )

    (root / "provider" / "p_sub" / "config.v2.toml").write_text(
        f"""providerId = "p_sub"
version = 2

[provider]
protocol = "openai-chat"
baseURL = "http://127.0.0.1:{mock_port}/p_sub/v1"
models = ["m1"]

[provider.auth]
type = "api_key"
apiKey = "sk-sub-static"
""",
        encoding="utf-8",
    )

    (root / "provider" / "p_img" / "config.v2.toml").write_text(
        f"""providerId = "p_img"
version = 2

[provider]
protocol = "openai-chat"
baseURL = "http://127.0.0.1:{mock_port}/p_img/v1"

[provider.models.vision-m1]
supportsVision = true

[provider.auth]
type = "api_key"
apiKey = "sk-img-static"
""",
        encoding="utf-8",
    )


def verify_m4(ev_dir_str, mock_log_str):
    ev = pathlib.Path(ev_dir_str)
    reqs = [
        json.loads(line)
        for line in pathlib.Path(mock_log_str).read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]

    # 1. dialect-provider-dir: config check passed + interface override hit /p_main_alt/v1
    chk = json.loads((ev / "dialect-config-check.stdout").read_text(encoding="utf-8"))
    assert chk.get("status") == "ok" and chk.get("provider_count") == 3, chk

    # 2. route-classify-image: plain text -> p_main_alt, image_url -> p_img
    assert (ev / "dialect-text.meta").read_text(encoding="utf-8").startswith("200")
    text_reqs = [r for r in reqs if "SCENARIO_DIALECT_TEXT" in r["prompt"]]
    assert len(text_reqs) == 1 and text_reqs[0]["provider"] == "p_main_alt", text_reqs
    assert text_reqs[0]["path"] == "/p_main_alt/v1/chat/completions", text_reqs

    assert (ev / "dialect-image.meta").read_text(encoding="utf-8").startswith("200")
    assert "IMAGE_ROUTE_OK" in (ev / "dialect-image.body").read_text(encoding="utf-8")
    img_reqs = [r for r in reqs if "SCENARIO_IMAGE" in r["prompt"]]
    assert len(img_reqs) == 1 and img_reqs[0]["provider"] == "p_img", img_reqs
    assert img_reqs[0]["model"] == "vision-m1", img_reqs

    # 3. multi-key-rotation: unpinned consecutive requests rotate across k1 and k2
    assert (ev / "dialect-rotate-1.meta").read_text(encoding="utf-8").startswith("200")
    assert (ev / "dialect-rotate-2.meta").read_text(encoding="utf-8").startswith("200")
    rot_reqs = [r for r in reqs if "SCENARIO_ROTATE" in r["prompt"]]
    assert len(rot_reqs) == 2, rot_reqs
    assert all(r["provider"] == "p_main_alt" for r in rot_reqs), rot_reqs
    assert {r["auth"] for r in rot_reqs} == {"Bearer sk-k1", "Bearer sk-k2"}, rot_reqs

    # 4. session-affinity: two requests with x-session-id: sess-42 pin same provider+key,
    #    then 500 on pinned provider clears pin and fails over to p_sub
    assert (ev / "dialect-affinity-1.meta").read_text(encoding="utf-8").startswith("200")
    assert (ev / "dialect-affinity-2.meta").read_text(encoding="utf-8").startswith("200")
    aff_reqs = [r for r in reqs if "SCENARIO_AFFINITY_1" in r["prompt"] or "SCENARIO_AFFINITY_2" in r["prompt"]]
    assert len(aff_reqs) == 2, aff_reqs
    assert aff_reqs[0]["provider"] == aff_reqs[1]["provider"] == "p_main_alt", aff_reqs
    assert aff_reqs[0]["auth"] == aff_reqs[1]["auth"], aff_reqs

    assert (ev / "dialect-affinity-500.meta").read_text(encoding="utf-8").startswith("200")
    assert "AFFINITY_FAILOVER_P_SUB_OK" in (ev / "dialect-affinity-500.body").read_text(encoding="utf-8")
    aff500_reqs = [r for r in reqs if "SCENARIO_AFFINITY_500" in r["prompt"]]
    assert [r["provider"] for r in aff500_reqs] == ["p_main_alt", "p_sub"], aff500_reqs


def main():
    cmd = sys.argv[1]
    if cmd == "write":
        write_dialect_config(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
    elif cmd == "verify":
        verify_m4(sys.argv[2], sys.argv[3])
    else:
        raise SystemExit(f"unknown command: {cmd}")


if __name__ == "__main__":
    main()
