# Server health and ontology inspection

用户可以通过 `rccv4 server start -c <path>` 启动 HTTP 服务，并经 `GET /health` 与 `GET /_routecodex/inspect` 只读观测服务健康、本体对象注册表与实时 Provider 健康快照。

## Sub-features

- `health-endpoint` returns HTTP 200 JSON with `status: "ok"`, `version: "v4-m1"`, and `generation: 1`.
- `inspect-endpoint` returns HTTP 200 JSON containing all 10 managed ontology objects and a `provider_health` snapshot array.

## How to get to it (user POV)

- 在隔离配置下启动 `rccv4 server start -c <config.toml>`。
- 请求 `GET /health` 与 `GET /_routecodex/inspect`。

## Driving it with verify-routecodex-v4

Preconditions:

- `verify-v4.sh launch` 已建立隔离 `HOME` 与 `scratch` 目录，并构建 `rccv4`。
- `verify-v4.sh doctor` 已确认隔离目录不指向生产 `~/.rcc` 或 `4444`/`7777`。

- **Run all M1 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/health.body`、`evidence/<run-id>/inspect.body` 与 `summary.json`。

## Gotchas

- `server status|restart|stop` 在 M1 返回 `M3_NOT_IMPLEMENTED` 与退出码 2，不属于本特性覆盖范围。
- 必须在空闲回环端口启动隔离实例，禁止占用 `4444`/`7777`。
