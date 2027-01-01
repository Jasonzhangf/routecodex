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


def chat_resp(model, content, reasoning=None, resp_id="chatcmpl-mock"):
    msg = {"role": "assistant", "content": content}
    if reasoning is not None:
        msg["reasoning_content"] = reasoning
    return json.dumps({
        "id": resp_id,
        "object": "chat.completion",
        "created": 1700000000,
        "model": model,
        "choices": [{
            "index": 0,
            "message": msg,
            "finish_reason": "stop",
        }],
    }).encode("utf-8")


def sse_responses_payload(model, reasoning, text):
    return (
        f'event: response.reasoning_summary_text.delta\ndata: {json.dumps({"type":"response.reasoning_summary_text.delta","delta":reasoning})}\n\n'
        f'event: response.output_text.delta\ndata: {json.dumps({"type":"response.output_text.delta","delta":text})}\n\n'
        f'event: response.completed\ndata: {json.dumps({"type":"response.completed","response":{"id":"resp-sse-fold","model":model}})}\n\n'
    ).encode("utf-8")


def sse_anthropic_payload(model, reasoning, text):
    return (
        f'event: message_start\ndata: {json.dumps({"type":"message_start","message":{"id":"msg-sse-fold","model":model}})}\n\n'
        'event: content_block_start\ndata: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}\n\n'
        f'event: content_block_delta\ndata: {json.dumps({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":reasoning}})}\n\n'
        'event: content_block_start\ndata: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}\n\n'
        f'event: content_block_delta\ndata: {json.dumps({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":text}})}\n\n'
        'event: message_delta\ndata: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}\n\n'
        'event: message_stop\ndata: {"type":"message_stop"}\n\n'
    ).encode("utf-8")


def sse_gemini_payload(model, reasoning, text):
    chunk1 = json.dumps({"modelVersion": model, "candidates": [{"content": {"parts": [{"text": reasoning, "thought": True}]}}]})
    chunk2 = json.dumps({"candidates": [{"content": {"parts": [{"text": text}]}, "finishReason": "STOP"}]})
    return f"data: {chunk1}\n\ndata: {chunk2}\n\n".encode("utf-8")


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
            "x_api_key": self.headers.get("x-api-key", ""),
            "anthropic_version": self.headers.get("anthropic-version", ""),
            "x_goog_api_key": self.headers.get("x-goog-api-key", ""),
            "content_type": self.headers.get("Content-Type", ""),
            "x_v4_custom": self.headers.get("X-V4-Custom", ""),
            "body": body,
        })

        if self.path.endswith("/images/generations"):
            return send_bytes(self, 200, json.dumps({
                "created": 1700000000,
                "data": [{"url": "https://example.invalid/m6-mock.png"}],
            }).encode("utf-8"))
        if "SCENARIO_SPLIT_MAIN" in prompt:
            return send_bytes(self, 200, chat_resp(model, "SPLIT_MAIN_OK" if provider == "p_main" else f"WRONG_{provider}"))
        if "SCENARIO_STREAM_CHAT" in prompt:
            c1 = json.dumps({"id": "c-inc", "object": "chat.completion.chunk", "model": model, "choices": [{"index": 0, "delta": {"role": "assistant", "content": "INC_C"}, "finish_reason": None}]})
            c2 = json.dumps({"id": "c-inc", "object": "chat.completion.chunk", "model": model, "choices": [{"index": 0, "delta": {"content": "INC_D"}, "finish_reason": "stop"}]})
            return send_bytes(self, 200, f"data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n".encode("utf-8"), "text/event-stream")
        if "SCENARIO_STREAM_RESP" in prompt:
            payload = (
                'event: response.created\ndata: {"type":"response.created","response":{"id":"r-inc","status":"in_progress"}}\n\n'
                'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"INC_A"}\n\n'
                'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"INC_B"}\n\n'
                f'event: response.completed\ndata: {json.dumps({"type":"response.completed","response":{"id":"r-inc","model":model,"status":"completed"}})}\n\n'
            )
            return send_bytes(self, 200, payload.encode("utf-8"), "text/event-stream")
        if "SCENARIO_STREAM_EMPTY_SSE" in prompt and provider == "p1":
            return send_bytes(self, 200, b"data: [DONE]\n\n", "text/event-stream")
        if "SCENARIO_STREAM_EMPTY_SSE" in prompt and provider == "p2":
            c = json.dumps({"id": "c-em", "object": "chat.completion.chunk", "model": model, "choices": [{"index": 0, "delta": {"role": "assistant", "content": "EMPTY_SSE_FAILOVER_OK"}, "finish_reason": "stop"}]})
            return send_bytes(self, 200, f"data: {c}\n\ndata: [DONE]\n\n".encode("utf-8"), "text/event-stream")
        if "SCENARIO_ANTHROPIC_AUTH" in prompt:
            return send_bytes(self, 200, messages_resp(model, "ANTHROPIC_AUTH_OK"))
        if "SCENARIO_GEMINI_AUTH" in prompt:
            return send_bytes(self, 200, gemini_resp("GEMINI_AUTH_OK"))
        if "SCENARIO_M7_STRIP" in prompt:
            return send_bytes(self, 200, responses_resp(model, "M7_STRIP_OK"))
        if "SCENARIO_M7_KEY401" in prompt:
            if self.headers.get("Authorization", "") == "Bearer sk-m7-bad":
                return send_bytes(self, 401, b'{"error":{"message":"BAD_KEY_401"}}')
            return send_bytes(self, 200, chat_resp(model, "KEY401_SIBLING_OK"))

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
        if "SCENARIO_REASONING_ONLY" in prompt and provider == "p1":
            return send_bytes(self, 200, chat_resp(model, None, reasoning="hidden chain only"))
        if "SCENARIO_REASONING_ONLY" in prompt and provider == "p2":
            return send_bytes(self, 200, format_for_path(self.path, model, "REASONING_FAILOVER_OK"))
        if "SCENARIO_REASONING_PLUS_TEXT" in prompt:
            return send_bytes(self, 200, chat_resp(model, "ANSWER_WITH_REASONING", reasoning="THINK_VISIBLE"))
        if "SCENARIO_CONT_TURN1" in prompt:
            return send_bytes(self, 200, chat_resp(model, "CONT_TURN1_REPLY", resp_id="resp-cont-1"))
        if "SCENARIO_CONT_TURN2" in prompt:
            return send_bytes(self, 200, chat_resp(model, "CONT_TURN2_REPLY", resp_id="resp-cont-2"))
        if "SCENARIO_NONVISION_IMG" in prompt:
            return send_bytes(self, 200, chat_resp(model, "NONVISION_FALLBACK_OK"))
        if "SCENARIO_M5_HEADER" in prompt:
            return send_bytes(self, 200, chat_resp(model, "HEADER_OK"))
        if "SCENARIO_SSE_FOLD_RESP" in prompt:
            return send_bytes(self, 200, sse_responses_payload(model, "R_THINK", "R_FOLD_OK"), "text/event-stream")
        if "SCENARIO_SSE_FOLD_ANT" in prompt:
            return send_bytes(self, 200, sse_anthropic_payload(model, "A_THINK", "A_FOLD_OK"), "text/event-stream")
        if "SCENARIO_SSE_FOLD_GEM" in prompt:
            return send_bytes(self, 200, sse_gemini_payload(model, "G_THINK", "G_FOLD_OK"), "text/event-stream")
        if "SCENARIO_COMPAT_TOOL" in prompt:
            return send_bytes(self, 200, json.dumps({
                "id": "chatcmpl-compat-tool",
                "object": "chat.completion",
                "model": model,
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": None,
                        "tool_calls": [{
                            "id": "call_ct_1",
                            "type": "function",
                            "function": {"name": "ns__rcdtool_alpha", "arguments": "{\"k\":\"v\"}"},
                        }],
                    },
                    "finish_reason": "tool_calls",
                }],
            }).encode("utf-8"))

        content = choose_content(prompt)
        return send_bytes(self, 200, format_for_path(self.path, model, content))


if __name__ == "__main__":
    HTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
