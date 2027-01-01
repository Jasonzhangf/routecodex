# Production cutover readiness

用户可以通过 `rccv4 start|restart|stop|status|watch` 在多端口或 `--port <PORT>` 单端口隔离配置下托管运行 `v4-m7`（支持显式选中 `enabled = false` 的 server 条目并经 `ROUTECODEX_V4_ONLY_PORT` 跨热重启传播），查询 `GET /v1/models` 暴露模型列表，使用协议对应鉴权头转发 `OpenAiImages` 图片生成与增量 SSE 流，自动剥离跨提供商 `encrypted_content` 密文与归一化嵌套函数工具，按 `(provider, key_alias)` 与 `(provider, model)` 独立冷却并执行 401 兄弟 Key 立即切换，依赖 `turn_route_split = true` 优先路由到 `main` 池及结构化 1 行 JSON 访问日志观测请求元数据（无密钥与正文）。

## Sub-features

- `multi-port-detached-lifecycle` starts two enabled servers on separate loopback ports via detached `rccv4 start`, verifies `status`, `watch -n 20 --no-wait`, `restart` (`generation` 1 -> 2 across both ports), and clean `stop`.
- `models-list-endpoint` returns OpenAI-compatible `GET /v1/models` JSON matching each server's configured `expose_models`.
- `incremental-sse-and-empty-failover` streams upstream `stream: true` SSE deltas incrementally on Direct Responses/Chat requests while preserving pre-commit `Empty502` failover on empty SSE streams.
- `protocol-auth-headers` sends `x-api-key` + `anthropic-version` to Anthropic upstreams and `x-goog-api-key` to Gemini upstreams.
- `images-generations-forwarding` forwards `POST /v1/images/generations` to the configured `OpenAiImages` pool and returns upstream JSON/status.
- `turn-route-split-and-access-log` routes standard text turns to `main` over `default` when `turn_route_split = true` and emits single-line JSON access logs without API keys or payloads.
- `single-port-canary-filter` allows `rccv4 start --port <PORT>` (and `server start|serve --port <PORT>`) to bind ONLY the matching server entry even when `enabled = false`, propagating `ROUTECODEX_V4_ONLY_PORT` across `SIGUSR1` restarts.
- `responses-compat-sanitize` flattens nested Chat-style function tools on Responses outbound requests, strips foreign `encrypted_content` from `reasoning` items (and `agent_message` parts when `compat_profile == "responses:xingchiapi-agent-message"`), and rotates on `COMPAT_INCOMPATIBLE_CIPHER_ONLY`.
- `key-and-model-cooldown-failover` cools down failing `(provider, key_alias)` entries on 401/403 (300s) and 429 (60s) with immediate sibling-key retry without provider-wide cooldown, and persists 404 model-unavailable cooldown (300s) resolving the next non-unavailable failover model.

## How to get to it (user POV)

- 使用 `rccv4 start -c <config.toml> --state-dir <dir>` 启动分离式托管进程（支持多端口 `enabled_servers`）。
- 请求 `GET /v1/models`、`POST /v1/images/generations` 以及 Anthropic/Gemini 上游路由。
- 使用 `rccv4 watch -n 20 --no-wait --state-dir <dir>` 查看 `<state_dir>/server.log` 中的 1 行 JSON 访问日志。

## Driving it with verify-routecodex-v4

Preconditions:

- `verify-v4.sh launch` 与 `doctor` 已通过，且隔离目录不指向 `~/.rcc`、`~/.rccv4` 或 `4444`/`7777`/`10000`。

- **Run all M0–M6 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/m6-*.body`、`evidence/<run-id>/m6-watch.stdout`、`evidence/<run-id>/mock-requests.jsonl` 与 `summary.json`。

## Gotchas

- `rccv4` 默认 `-c` 指向 `~/.rcc/config.toml`；实证脚本必须显式传入隔离配置与 `--state-dir`。
- Gemini 上游路径使用 `:streamGenerateContent` 切换流模式，`should_stream_upstream` 对 Gemini 保守保持非流避免无 `?alt=sse` 的 JSON 数组流。
