# Chat forwarding

用户通过公开 OpenAI Chat 入口发送请求，RouteCodex 将请求转发到配置的受控上游并把模型响应返回客户端。这个 Feature 证明公开 HTTP 入口、配置读取、Provider 转发和客户端响应在同一条隔离路径上工作。

## Sub-features

- `chat-http-200` returns HTTP 200 from the public `/v1/chat/completions` entry.
- `chat-content` returns the controlled upstream assistant content `VERIFY_OK`.
- `upstream-side-effect` records the actual upstream request containing the user message `ping`.

## How to get to it (user POV)

- 向 RouteCodex 的 `POST /v1/chat/completions` 发送 JSON 请求：

  ```json
  {"model":"p1.m1","messages":[{"role":"user","content":"ping"}],"stream":false}
  ```

- 查看客户端响应，并核对配置的受控上游确实收到该请求。

## Driving it with verify-routecodex

Preconditions:

- `scripts/verify-routecodex.sh launch` 已启动隔离 RouteCodex server 和受控 OpenAI Chat 上游。
- `scripts/verify-routecodex.sh doctor` 通过。

- **Drive chat feature.** Run `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive chat-forwarding`. Exit code `0`.
- **Verify client response.** Evidence `chat-forwarding/http_code.txt` contains `200`; `chat-forwarding/response.json` has `choices[0].message.content == "VERIFY_OK"`; `chat-forwarding/result.txt` records `response=VERIFY_OK`.
- **Verify upstream side effect.** Evidence `chat-forwarding/mock-requests.jsonl` contains the request handled by the controlled upstream; `chat-forwarding/upstream-result.txt` records `upstream_requests>=1` and `body_contains_ping=true`.
- **Keep evidence after cleanup.** Run `scripts/verify-routecodex.sh cleanup`; `chat-forwarding/response.json` and `mock-requests.jsonl` still exist.

## Gotchas

- 只拿到客户端 200 不足以证明路径正确；必须同时核对受控上游实际收到的请求体。
- 该 Feature 使用受控上游，不代表真实第三方 Provider 已连通或生产配置已修改。
- 请求失败时不要切换生产实例重试；保留隔离 run 的原始响应和上游日志后再定位。