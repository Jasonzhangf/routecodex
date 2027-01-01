# Protocol matrix, compat profiles, and Responses WebSocket

用户可以通过单一 RouteCodex V4 入口访问 `POST /v1/chat/completions`、`POST /v1/responses`、`GET /v1/responses`（WebSocket）、`POST /v1/messages` 与 `POST /v1beta/models/<model>:generateContent`（及 `:streamGenerateContent`），在同协议 `Direct` 与跨协议 `Relay` 模式下完成 JSON/SSE/WS 往返，并按 Provider 静态 `compat_profile` 执行 RFC 6901 字段裁剪与重命名。

## Sub-features

- `responses-json` returns HTTP 200 Responses JSON (`object: "response"`, `status: "completed"`) for `POST /v1/responses`.
- `responses-sse` returns HTTP 200 `text/event-stream` containing `event: response.completed` for `POST /v1/responses` with `stream: true`.
- `messages-json` returns HTTP 200 Anthropic Messages JSON (`type: "message"`, `role: "assistant"`) for `POST /v1/messages`.
- `messages-sse` returns HTTP 200 `text/event-stream` containing `message_stop` for `POST /v1/messages` with `stream: true`.
- `gemini-json` returns HTTP 200 Gemini JSON (`candidates[0].content.parts`) for `POST /v1beta/models/m1:generateContent`.
- `relay-cross-protocol` normalizes inbound Responses/Messages/Gemini requests onto an `openai-chat` upstream (or vice versa) and projects responses back to the caller protocol.
- `compat-deepseek-console` drops `/store` and renames `/max_completion_tokens` to `/max_tokens` before upstream dispatch.
- `responses-ws` upgrades `GET /v1/responses` to RFC 6455 WebSocket and completes a 2-turn Responses JSON roundtrip through `WsSession` FSM.

## How to get to it (user POV)

- 在隔离配置中声明 `endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]` 与带 `compat_profile = "deepseek_console"` 的 Provider。
- 通过 HTTP/SSE 或 WebSocket 向公开路由发送请求。

## Driving it with verify-routecodex-v4

Preconditions:

- 受控 Python mock 上游与隔离 `rccv4 server start` 已在回环随机端口启动。

- **Run all M2 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/responses-*.body`、`messages-*.body`、`gemini-json.body`、`compat-deepseek.body`、`ws-responses.json` 与 `mock-requests.jsonl`。

## Gotchas

- `compat_profile` 验证必须检查 `mock-requests.jsonl` 中上游真实收到的 `body` 字段（确认无 `store`、有 `max_tokens` 且无 `max_completion_tokens`）。
- WebSocket 探测使用 `scripts/ws_probe.py`（纯 Python 标准库 RFC 6455 实现），不依赖第三方 `websockets` 包。
