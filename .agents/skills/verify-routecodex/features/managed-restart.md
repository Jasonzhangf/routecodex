# Managed restart

验证隔离实例上的公开 `rccv3 server restart --config <isolated-config>` 正式重启闭环，不触碰生产监听端口。

## Sub-features

- `restart-cli`：`rccv3 server restart --config <isolated-config>` 退出码为 `0`。
- `post-restart-health`：重启后同一隔离端口 `/health` 恢复 HTTP 200 且 `status = "ok"`。
- `post-restart-forwarding`：重启后经公开 `/v1/chat/completions` 发送请求仍正常转发至受控上游并返回 `VERIFY_OK`。

## How to get to it (user POV)

- 在隔离 HOME 与随机端口启动 `rccv3 server start --config <isolated-config>`。
- 运行正式 `rccv3 server restart --config <isolated-config>`，随后重新请求 `/health` 与 `/v1/chat/completions`。

## Driving it with verify-routecodex

- 运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive managed-restart`，退出码为 `0`。
- 核对证据目录 `managed-restart/` 下的 `restart.stdout`、`post-restart-health.json`、`post-restart-chat.json` 与 `result.txt`。

## Gotchas

- 只能使用正式 `rccv3 server restart`，禁止用 `stop` + `start` 冒充重启。
- 必须使用隔离 HOME、隔离配置和随机端口，禁止操作线上 `4444` / `7777` 实例。
- 重启后需要同时核对 `/health` 与一次真实公开入口请求，不能只看进程退出码。
