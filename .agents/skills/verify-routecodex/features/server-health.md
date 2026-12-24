# Server health

用户启动隔离的 V3 server，并从公开 HTTP `/health`、`/_routecodex/dagpipe/inspect` 与 `rccv3 server status` 确认服务身份、监听端口及已编译芯片链在线状态。

## Sub-features

- `health-identity`：`GET /health` 返回 HTTP 200，`status = "ok"`、`server_id = "verify_isolated"` 且 `port` 与隔离端口精确一致。
- `dagpipe-inspect`：`GET /_routecodex/dagpipe/inspect` 返回 HTTP 200 且 `native_chip_chains` 非空。
- `server-status`：`rccv3 server status --config <isolated-config>` 退出码为 `0`。

## How to get to it (user POV)

- 启动隔离的 `rccv3 server start --config <isolated-config>`。
- 访问 `GET /health`、`GET /_routecodex/dagpipe/inspect` 并运行 `rccv3 server status --config <isolated-config>`。

## Driving it with verify-routecodex

- 运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive server-health`，退出码为 `0`。
- 核对证据目录 `server-health/` 下的 `health.json`、`dagpipe-inspect.json`、`status.stdout` 与 `result.txt`。

## Gotchas

- `/health` 必须同时匹配 `status = "ok"`、`server_id = "verify_isolated"` 和本次隔离端口。
- `/_routecodex/dagpipe/inspect` 的 `native_chip_chains` 为空时不能判定在线闭环通过。
- 该 Feature 只证明服务健康与芯片链输出，不替代请求转发实证。
