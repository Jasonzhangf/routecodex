# Chat forwarding

用户通过公开 OpenAI Chat 入口发送非流式 JSON 与流式 SSE 请求，RouteCodex 将请求转发到受控上游并把模型响应完整返回客户端。

## Sub-features

- `chat-json-200`：公开 `POST /v1/chat/completions`（`stream: false`）返回 HTTP 200 且 `choices[0].message.content == "VERIFY_OK"`。
- `chat-sse-stream`：公开 `POST /v1/chat/completions`（`stream: true`）返回 HTTP 200 SSE 事件流，包含 `VERIFY_OK` 并以 `data: [DONE]` 正常封口。
- `upstream-side-effect`：受控上游 `mock-requests.jsonl` 真实记录了 `ping-json` 与 `ping-sse`（`stream == true`）两次上游调用。

## How to get to it (user POV)

- 向 `POST /v1/chat/completions` 发送 OpenAI Chat 非流式或流式请求（`stream: false/true`）。
- 在响应中检查 `choices[0].message.content`；流式响应以 `data: [DONE]` 封口。

## Driving it with verify-routecodex

- 运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive chat-forwarding`，退出码为 `0`。
- 核对证据目录 `chat-forwarding/` 下的 `response.json`、`response.sse`、`result.txt`、`mock-requests.jsonl` 与 `upstream-result.txt`。

## Gotchas

- 必须在隔离随机端口的实例上验证，不能复用真实用户配置或线上监听端口。
- 除 HTTP 200 外还要核对受控上游 `mock-requests.jsonl`，防止假成功。
- 该 Feature 只证明受控上游转发链路，不证明真实第三方 Provider 可用。
