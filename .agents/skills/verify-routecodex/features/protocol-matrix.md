# Protocol matrix

用户通过同一隔离监听器的公开多协议入口（OpenAI Responses、Anthropic Messages、Gemini GenerateContent）发送请求，验证 `Inbound -> Chat Process -> Outbound` 跨协议无损转换与流式封口。

## Sub-features

- `responses-json`：`POST /v1/responses`（`stream: false`）返回 HTTP 200 且响应包含 `VERIFY_OK`。
- `responses-sse`：`POST /v1/responses`（`stream: true`）返回 HTTP 200 SSE 流，包含 `VERIFY_OK` 与 `response.completed` 终态事件。
- `anthropic-messages`：`POST /v1/messages` 返回 HTTP 200 且 `content[].text == "VERIFY_OK"`。
- `gemini-generate-content`：`POST /v1beta/models/m1:generateContent` 返回 HTTP 200 且 `candidates[0].content.parts[].text == "VERIFY_OK"`。

## How to get to it (user POV)

- 向隔离监听器分别发送 `/v1/responses`、`/v1/messages` 与 `/v1beta/models/<model>:generateContent` 请求。
- 检查 JSON 响应正文或 SSE 事件流中的协议原生字段。

## Driving it with verify-routecodex

- 运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive protocol-matrix`，退出码为 `0`。
- 核对证据目录 `protocol-matrix/` 下的 `responses.json`、`responses.sse`、`anthropic.json`、`gemini.json`、`mock-requests.jsonl` 与 `result.txt`。

## Gotchas

- 四个协议入口都必须走同一隔离监听器与同一受控 mock 上游。
- Responses SSE 必须验证包含 `VERIFY_OK` 且有 `response.completed` 终态，不能只验证 HTTP 200。
- 不得复用线上 `4444` / `7777` / `10000` 监听端口。
