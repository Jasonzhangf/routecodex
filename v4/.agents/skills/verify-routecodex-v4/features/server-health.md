# Server health and ontology inspection

用户可以通过 `rccv4 server start -c <path> --state-dir <dir>` 启动托管 HTTP 服务，并经 `GET /health` 与 `GET /_routecodex/inspect` 只读观测服务健康、代际、`supervisor_pid`、本体对象注册表与实时 Provider 健康快照。

## Sub-features

- `health-endpoint` returns HTTP 200 JSON with `status: "ok"`, `version: "v4-m6"`, `generation`, `supervisor_pid`, `server_id`, and `port`.
- `inspect-endpoint` returns HTTP 200 JSON containing all 10 managed ontology objects and a `provider_health` snapshot array.

## How to get to it (user POV)

- 在隔离配置下启动 `rccv4 server start -c <config.toml> --state-dir <dir>`。
- 请求 `GET /health` 与 `GET /_routecodex/inspect`。

## Driving it with verify-routecodex-v4

Preconditions:

- `verify-v4.sh launch` 已建立隔离 `HOME` 与 `scratch` 目录，并构建 `rccv4`。
- `verify-v4.sh doctor` 已确认隔离目录不指向生产 `~/.rcc`、`~/.rccv4` 或 `4444`/`7777`。

- **Run all M3 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/health.body`、`evidence/<run-id>/health-gen2.body`、`evidence/<run-id>/inspect.body` 与 `summary.json`。

## Gotchas

- `server status|restart|stop` 的完整生命周期验证位于 [managed-restart.md](./managed-restart.md)。
- 必须在空闲回环端口启动隔离实例，禁止占用 `4444`/`7777`。
