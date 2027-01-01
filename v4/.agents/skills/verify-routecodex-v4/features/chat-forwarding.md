# Chat completions forwarding

用户可以通过 `POST /v1/chat/completions` 发送 OpenAI Chat 请求（非流式 JSON 与 `stream: true` SSE），经 V4 静态路由、`DispatchAuth` 线性租约与协议结算电路转发至上游并回收真实请求轨迹。

## Sub-features

- `chat-json-forwarding` returns HTTP 200 JSON preserving provider assistant content and records the upstream call in `mock-requests.jsonl`.
- `chat-sse-forwarding` returns HTTP 200 `text/event-stream` with `chat.completion.chunk` frames terminated by `data: [DONE]`.

## How to get to it (user POV)

- 在隔离配置中声明指向受控 mock 上游的 `openai-chat` Provider 与 `default` 路由池。
- 向 `POST /v1/chat/completions` 发送非流式与 `stream: true` 请求。

## Driving it with verify-routecodex-v4

Preconditions:

- 受控 Python mock 上游与隔离 `rccv4 server start` 已在回环随机端口启动。

- **Run all M1 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/chat-json.body`、`chat-sse.body` 与 `mock-requests.jsonl`。

## Gotchas

- 必须同时核对客户端响应内容与 `mock-requests.jsonl` 中上游真实收到的请求体和鉴权头。
- 上游响应在提交客户端前会完整缓冲再经 `v4-protocol` 结算电路投影为 JSON 或 SSE。
