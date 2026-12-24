# Server health

用户可以启动隔离的 V3 server，并从公开 HTTP `/health` 和 `rccv3 server status` 确认 server 身份与监听端口。这个 Feature 证明 server 生命周期入口和健康查询在隔离环境中可用。

## Sub-features

- `health-ready` returns HTTP 200 with status `ok`.
- `health-identity` reports the exact isolated bind address and port.
- `server-status` returns a successful status query for the isolated config.

## How to get to it (user POV)

- 运行 `rccv3 server start --config <isolated-config>`。
- 用 HTTP 访问 `http://127.0.0.1:<port>/health`。
- 运行 `rccv3 server status --config <isolated-config>`。

## Driving it with verify-routecodex

Preconditions:

- `scripts/verify-routecodex.sh launch` 已启动隔离 server 并等待 `/health` ready。
- `scripts/verify-routecodex.sh doctor` 通过。

- **Drive health feature.** Run `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive server-health`. Exit code `0`.
- **Verify HTTP identity.** Evidence `server-health/http_code.txt` contains `200`; `server-health/health.json` contains `status = "ok"` and `port` equal to the run's isolated port; `server-health/result.txt` summarizes `status=ok` and `port=<isolated-port>`.
- **Verify status command.** Evidence `server-health/status.exit` contains `0` and `status.stdout` records the public CLI response.
- **Keep evidence after cleanup.** Run `scripts/verify-routecodex.sh cleanup`; `.appsdk-control/verification/routecodex/evidence/<run-id>/server-health/health.json` still exists.

## Gotchas

- `/health` 返回 200 但端口或 `server_id` 不匹配时不能算通过；必须核对本次 run 的隔离端口。
- `/health` 成功不代表 Chat 转发成功；Chat 行为由 `chat-forwarding` Feature 单独证明。
- Cleanup 后端口应关闭；若端口仍开放，先用记录的精确 PID 调查，不得用 `pkill` 或 `killall`。