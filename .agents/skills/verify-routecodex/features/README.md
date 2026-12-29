# RouteCodex verification map

本目录是 `verify-routecodex` 的公开入口实证 Feature 地图，覆盖 RouteCodex V3 透明代理的核心用户契约。

## Baseline preconditions

- 从仓库根目录运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh launch`（或一键运行 `npm run verify:empirical`），只驱动本次启动的隔离实例。
- 优先绑定仓库候选构建 `v3/dist/bin/rccv3`，并将精确二进制路径与版本号记录到 `launch/binary-identity.txt` 与 `run.json`。
- 同时隔离 `HOME`、`ROUTECODEX_V3_STATE_DIR`、业务端口 `PORT`、管理端口 `ROUTECODEX_V3_ADMIN_BIND` 与受控上游端口 `MOCK_PORT`；绝不读写生产 `~/.rcc/config.toml` 或 `4444`/`7777`/`8777`。
- `scripts/verify-routecodex.sh doctor` 通过后方可执行 Drive；证据独立保存在 `.appsdk-control/verification/routecodex/evidence/<run-id>/` 并在 Cleanup 后存活。

## Driving conventions

- 只通过公开 CLI（`rccv3 init`、`rccv3 config check`、`rccv3 server start/status/restart/stop`）、公开 HTTP/SSE 入口与受控上游边界驱动，不调用内部私有结构或源码字符串断言。
- 同时核对客户端可观察响应（JSON 与 SSE 帧流）及受控上游捕获的真实请求副作用（`mock-requests.jsonl`）。

## Features

- [Config validation](./config-validation.md)：隔离 `rccv3 init`、合法多协议配置校验与非法配置非零拒绝。
- [Server health](./server-health.md)：隔离 server 启动、`/health` 身份匹配、`/_routecodex/dagpipe/inspect` 电路巡检与 `server status`。
- [Chat forwarding](./chat-forwarding.md)：公开 `/v1/chat/completions` 的 JSON 与 `stream: true` SSE 流式转发及上游请求捕获核验。
- [Protocol matrix](./protocol-matrix.md)：公开 `/v1/responses`（JSON + SSE `response.completed`）、Anthropic `/v1/messages` 与 Gemini `/v1beta/models/m1:generateContent` 跨协议无损转发。
- [Error failover](./error-failover.md)：客户端与 Provider 错误解耦——非最后候选 HTTP 500 透明切换 `p1 -> p2`、上游 200 空正文判内部 502 切换 `p1 -> p2`、全部候选耗尽时原始 Provider HTTP 429 不进入客户端并中止连接。
- [Tool harvest](./tool-harvest.md)：上游正文中泄露的 `<tool_call><invoke...>` 标记剥离、原生 `tool_calls` 结构化收割与 `finish_reason = "tool_calls"` 终态转换。
- [Managed restart](./managed-restart.md)：隔离实例上的公开 `rccv3 server restart` 代际切换、端口健康恢复与重启后真实请求转发。
