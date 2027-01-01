#!/usr/bin/env python3
"""Controlled loopback mock upstream for verify-routecodex-v4."""
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = int(sys.argv[1])
LOG_PATH = sys.argv[2]
LEAKED_TOOL_CALL = (
    '<tool_call><invoke name="get_weather">'
    '<parameter name="city">SF</parameter>'
    '</invoke></tool_call>'
)


def log_req(entry):
    with open(LOG_PATH, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(entry) + "\n")


def extract_text(val):
    if isinstance(val, str):
        return val
    if isinstance(val, list):
        parts = []
        for item in val:
            if isinstance(item, str):
                parts.append(item)
            elif isinstance(item, dict):
                if isinstance(item.get("text"), str):
                    parts.append(item["text"])
                elif "content" in item:
                    parts.append(extract_text(item["content"]))
        return " ".join(p for p in parts if p)
    return ""


def extract_prompt(body):
    msgs = body.get("messages")
    if isinstance(msgs, list) and msgs and isinstance(msgs[-1], dict):
        return extract_text(msgs[-1].get("content", ""))
    if "input" in body:
        return extract_text(body.get("input"))
    contents = body.get("contents")
    if isinstance(contents, list) and contents and isinstance(contents[-1], dict):
        return extract_text(contents[-1].get("parts", []))
    return ""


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


def responses_resp(model, content):
    return json.dumps({
        "id": "resp-mock",
        "object": "response",
        "status": "completed",
        "model": model,
        "output": [{
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": content}],
        }],
    }).encode("utf-8")


def messages_resp(model, content):
    return json.dumps({
        "id": "msg-mock",
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [{"type": "text", "text": content}],
        "stop_reason": "end_turn",
    }).encode("utf-8")


def gemini_resp(content):
    return json.dumps({
        "candidates": [{
            "content": {"role": "model", "parts": [{"text": content}]},
            "finishReason": "STOP",
        }],
    }).encode("utf-8")


def format_for_path(path, model, content):
    if path.endswith("/responses"):
        return responses_resp(model, content)
    if path.endswith("/messages"):
        return messages_resp(model, content)
    if ":generateContent" in path or ":streamGenerateContent" in path:
        return gemini_resp(content)
    return chat_resp(model, content)


def send_bytes(handler, status, body, content_type="application/json"):
    handler.send_response(status)
    handler.send_header("Content-Type", content_type)
    handler.send_header("Content-Length", str(len(body)))
    handler.end_headers()
    handler.wfile.write(body)


def choose_content(prompt):
    for marker, text in (
        ("SCENARIO_TOOL_HARVEST", LEAKED_TOOL_CALL),
        ("SCENARIO_COMPAT_DEEPSEEK", "COMPAT_DEEPSEEK_OK"),
        ("SCENARIO_RESP_JSON", "RESP_JSON_OK"),
        ("SCENARIO_RESP_SSE", "RESP_SSE_OK"),
        ("SCENARIO_MSG_JSON", "MSG_JSON_OK"),
        ("SCENARIO_MSG_SSE", "MSG_SSE_OK"),
        ("SCENARIO_GEMINI_JSON", "GEMINI_JSON_OK"),
        ("SCENARIO_RELAY_MSG", "RELAY_MSG_OK"),
        ("SCENARIO_WS_TURN1", "WS_TURN1_OK"),
        ("SCENARIO_WS_TURN2", "WS_TURN2_OK"),
        ("SCENARIO_IMAGE", "IMAGE_ROUTE_OK"),
        ("SCENARIO_DIALECT_TEXT", "DIALECT_TEXT_OK"),
        ("SCENARIO_ROTATE", "ROTATE_OK"),
        ("SCENARIO_AFFINITY", "AFFINITY_OK"),
        ("SCENARIO_JSON", "CHAT_JSON_OK"),
    ):
        if marker in prompt:
            return text
    return "CHAT_SSE_OK"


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
        prompt = extract_prompt(body)
        log_req({
            "provider": provider,
            "path": self.path,
            "model": model,
            "prompt": prompt,
            "auth": self.headers.get("Authorization", ""),
            "body": body,
        })

        if "SCENARIO_500" in prompt and provider == "p1":
            return send_bytes(self, 500, b'{"error":{"message":"P1_BOOM_500"}}')
        if "SCENARIO_500" in prompt and provider == "p2":
            return send_bytes(self, 200, format_for_path(self.path, model, "FAILOVER_RECOVERED_BY_P2"))
        if "SCENARIO_AFFINITY_500" in prompt and provider in ("p_main", "p_main_alt"):
            return send_bytes(self, 500, b'{"error":{"message":"P_MAIN_BOOM_500"}}')
        if "SCENARIO_AFFINITY_500" in prompt and provider == "p_sub":
            return send_bytes(self, 200, format_for_path(self.path, model, "AFFINITY_FAILOVER_P_SUB_OK"))
        if "SCENARIO_EMPTY" in prompt and provider == "p1":
            return send_bytes(self, 200, b"")
        if "SCENARIO_EMPTY" in prompt and provider == "p2":
            return send_bytes(self, 200, format_for_path(self.path, model, "EMPTY_RECOVERED_BY_P2"))
        if "SCENARIO_429_ALL" in prompt:
            return send_bytes(self, 429, b'{"error":{"message":"RAW_UPSTREAM_429_SECRET"}}')

        content = choose_content(prompt)
        return send_bytes(self, 200, format_for_path(self.path, model, content))


if __name__ == "__main__":
    HTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
