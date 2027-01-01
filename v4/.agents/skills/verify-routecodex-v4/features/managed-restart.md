# Managed supervisor restart and lifecycle

用户可以通过 `rccv4 server start|status|restart|stop` 管理单一 supervisor 与受控子进程代际，经 `SIGUSR1` 触发热重启（`generation` 递增且 `supervisor_pid` 保持不变），并经 `SIGTERM` 干净停机。

## Sub-features

- `supervised-start` launches `rccv4 server start -c <config.toml> --state-dir <dir>` spawning child `server serve --generation 1`, writing `supervisor-state.json` atomically, and serving `GET /health` with `version: "v4-m3"`, `generation: 1`, and `supervisor_pid > 0`.
- `status-query` runs `rccv4 server status --state-dir <dir>` returning JSON with `alive: true`, `child_alive: true`, and `generation: 1`.
- `hot-restart` runs `rccv4 server restart --state-dir <dir>` emitting exit 0 and `generation: 2` under the same `supervisor_pid`, after which `GET /health` confirms `generation: 2` and a real `POST /v1/chat/completions` succeeds.
- `clean-stop` runs `rccv4 server stop --state-dir <dir>` emitting exit 0 and `{"status":"stopped"}` while exiting the supervisor PID cleanly.

## How to get to it (user POV)

- 使用 `--state-dir <dir>` 或 `$ROUTECODEX_V4_STATE_DIR` 启动 `rccv4 server start -c <config.toml>`。
- 依次调用 `rccv4 server status`、`rccv4 server restart`、`GET /health`、`POST /v1/chat/completions` 与 `rccv4 server stop`。

## Driving it with verify-routecodex-v4

Preconditions:

- `verify-v4.sh launch` 已建立隔离 `HOME` 与 `scratch` 目录，并构建 `rccv4`。
- `verify-v4.sh doctor` 已确认隔离目录不指向生产 `~/.rcc` 或 `4444`/`7777`。

- **Run all M3 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/health.body`、`status-gen1.stdout`、`restart-gen2.stdout`、`health-gen2.body`、`post-restart-chat.body`、`stop.stdout` 与 `summary.json`。

## Gotchas

- 隔离验证必须传入独立 `--state-dir <scratch>/state`，禁止读写默认 `~/.rccv4`。
- 禁止使用 `pkill` 或 `killall` 停止测试进程；仅通过 `rccv4 server stop` 或精确 PID 信号清理。
