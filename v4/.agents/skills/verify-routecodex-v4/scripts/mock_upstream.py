#!/usr/bin/env python3
"""Controlled loopback mock upstream for verify-routecodex-v4."""
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = int(sys.argv[1])
LOG_PATH = sys.argv[2]


def log_req(entry):
    with open(LOG_PATH, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(entry) + "\n")


def chat_resp(model, content):
    return json.dumps({
        "id": "chatcmpl-mock",
        "object": "chat.completion",
        "created": 1700000000,
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": content},
            "finish_reason": "stop",
        }],
    }).encode("utf-8")


def send_bytes(handler, status, body, content_type="application/json"):
    handler.send_response(status)
    handler.send_header("Content-Type", content_type)
    handler.send_header("Content-Length", str(len(body)))
    handler.end_headers()
    handler.wfile.write(body)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        return

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length)
        body = json.loads(raw.decode("utf-8") or "{}")
        parts = [p for p in self.path.split("/") if p]
        provider = parts[0] if parts else "unknown"
        model = body.get("model", "mock-model")
        msgs = body.get("messages") or []
        prompt = str(msgs[-1].get("content", "")) if msgs and isinstance(msgs[-1], dict) else ""
        log_req({
            "provider": provider,
            "path": self.path,
            "model": model,
            "prompt": prompt,
            "auth": self.headers.get("Authorization", ""),
        })

        if "SCENARIO_500" in prompt and provider == "p1":
            return send_bytes(self, 500, b'{"error":{"message":"P1_BOOM_500"}}')
        if "SCENARIO_500" in prompt and provider == "p2":
            return send_bytes(self, 200, chat_resp(model, "FAILOVER_RECOVERED_BY_P2"))
        if "SCENARIO_EMPTY" in prompt and provider == "p1":
            return send_bytes(self, 200, b"")
        if "SCENARIO_EMPTY" in prompt and provider == "p2":
            return send_bytes(self, 200, chat_resp(model, "EMPTY_RECOVERED_BY_P2"))
        if "SCENARIO_429_ALL" in prompt:
            return send_bytes(self, 429, b'{"error":{"message":"RAW_UPSTREAM_429_SECRET"}}')

        content = "CHAT_JSON_OK" if "SCENARIO_JSON" in prompt else "CHAT_SSE_OK"
        return send_bytes(self, 200, chat_resp(model, content))


if __name__ == "__main__":
    HTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
