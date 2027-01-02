---
name: verify-routecodex-v4
description: "RouteCodex V4 隔离实证验证：以独立 HOME、state-dir、临时目录与随机回环端口通过 rccv4 CLI（start/restart/stop/status/watch 及既有 server *，含 --port 单端口过滤）、HTTP/SSE 与 WebSocket 入口验证配置校验与 V2/V3 provider 目录方言、15 芯片/10 本体表巡检、/health（v4-m7 + generation + supervisor_pid + server_id + port）、多端口分离式托管热重启与停机、disabled server --port 金丝雀过滤与 ROUTECODEX_V4_ONLY_PORT 热重启传播、GET /v1/models、POST /v1/images/generations、四协议矩阵（Direct/Relay）、上游增量 SSE 透传与空流 Empty502 切换、Responses encrypted_content 剥离与嵌套函数工具归一化、401 兄弟 Key 立即切换与冷却隔离、Anthropic/Gemini 协议鉴权头、turn_route_split 路由偏好、脱敏 1 行 JSON 访问日志、compat_profile 字段变换与双向命名空间还原、tool_call 泄露收割、Responses WS 双轮往返、previous_response_id 续轮、推理保真与 reasoning-only Empty502、非视觉图片降级、全 4 协议上游 SSE 折叠、自定义 provider header 透传、意图路由、会话亲和与失败切换、多 Key 轮询及错误切换与 429 全耗尽中止，精确清理 PID 与 scratch 后保留证据。"
---

# RouteCodex V4 隔离实证验证

一键执行：`bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`

## Launch

创建隔离 `HOME` 与 `v4/build-control/temp/run-<id>`，构建或定位 `rccv4` 候选二进制并写入 `binary-identity.txt`。

## Doctor

只读核验候选二进制可执行、隔离目录不指向生产 `~/.rcc`、`/tmp` 或 `4444`/`7777`/`10000`，并输出 `doctor.json`。

## Drive

1. 通过公开 CLI 驱动 `rccv4 config check -c <file>` 与 `rccv4 ontology inspect`，覆盖合法配置、`oauth` 拒绝、未知协议拒绝、缺失 `default` 路由池拒绝与 10 对象清单检查。
2. 在空闲回环端口启动受控 Python mock 上游与隔离托管 `rccv4 server start -c <cfg> --state-dir <scratch>/state`，通过公开 CLI、HTTP/SSE 与 WebSocket 入口驱动：
   - `GET /health`（`version == "v4-m7"`, `generation == 1`, `supervisor_pid > 0`, `server_id`, `port`）与 `GET /_routecodex/inspect`
   - `rccv4 server status --state-dir <scratch>/state`（`alive == true`, `generation == 1`）
   - `POST /v1/chat/completions` JSON 与 `stream: true` SSE（校验 `data: [DONE]`）
   - `POST /v1/responses` JSON 与 SSE（`event: response.completed`）、`POST /v1/messages` JSON 与 SSE（`message_stop`）、`POST /v1beta/models/m1:generateContent` JSON 及跨协议 `Relay` 转发
   - `compat_profile = "deepseek_console"` 裁剪 `/store` 并重命名 `/max_completion_tokens` -> `/max_tokens`
   - `<tool_call><invoke name="get_weather"><parameter name="city">SF</parameter></invoke></tool_call>` 泄露收割为结构化 `tool_calls`
   - `GET /v1/responses` WebSocket 双轮 JSON 往返（`scripts/ws_probe.py`）
   - `rccv4 server restart --state-dir <scratch>/state`（`generation == 2`, 同 `supervisor_pid`），校验重启后 `GET /health` 与 `POST /v1/chat/completions` 均成功
   - `rccv4 server stop --state-dir <scratch>/state`（干净退出且 supervisor PID 终止）
   - `p1` HTTP 500 -> `p2` 200、`p1` 空 200 -> 内部 502 -> `p2` 200、`p1`/`p2` 双 429 全耗尽中止连接（不泄露 HTTP 429 或原始错误正文）。
3. 使用 `scripts/verify_m4.py` 验证 V2/V3 方言、`routes.main`+`sub` 自动合成 `default`、视觉分类、会话亲和与失败切换、多 Key 轮询。
4. 使用 `scripts/verify_m5.py` 验证 reasoning-only `Empty502`、`previous_response_id` 续轮、非视觉图片降级、生产 compat profile 与双向命名空间还原、全 4 协议上游 SSE 折叠与自定义 provider headers。
5. 使用 `scripts/verify_m6.py` 验证 M6/M7 生产切流与金丝雀就绪度：
   - `multi-port-detached-lifecycle`：分离式 `rccv4 start` 双端口、`status`、`watch -n 20 --no-wait`、`restart`（双端口 `generation` 1 -> 2）与 `stop`
   - `single-port-canary-filter`：`rccv4 start --port <port_c>` 启动 `enabled = false` 的 `srv_canary` 并经 `restart`（`generation` 1 -> 2）保持单端口隔离
   - `responses-compat-sanitize`：Responses 出口剥离 `reasoning.encrypted_content`、`agent_message` 密文分片并归一化嵌套函数工具
   - `key-and-model-cooldown-failover`：401 冷却失败 Key 并立即切换同 Provider 兄弟 Key，后续请求跳过冷却 Key
   - `models-list-endpoint`：`GET /v1/models` 返回各端口 `expose_models`
   - `incremental-sse-and-empty-failover`：Direct Responses/Chat 上游 `stream: true` 增量 SSE 透传与空 SSE 预提交 `Empty502` 切换
   - `protocol-auth-headers`：Anthropic `x-api-key` + `anthropic-version` 与 Gemini `x-goog-api-key` 校验
   - `images-generations-forwarding`：`POST /v1/images/generations` 转发至 `OpenAiImages` 池
   - `turn-route-split-and-access-log`：`turn_route_split = true` 优先选 `main` 而非 `default`，且 `server.log` 含脱敏 1 行 JSON 访问日志。

## Evidence

Targeted terminal-failure replay (candidate binary required):

```bash
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --output build-control/sse-error-stream
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --stream false --output build-control/sse-error-buffered
python3 v4/.agents/skills/verify-routecodex-v4/scripts/verify_sse_failure.py --binary v4/target/debug/rccv4 --mode truncated --output build-control/transport-health
```

The loopback-only script uses isolated HOME and random ports. It checks pre-header abort without heartbeat or error-body leakage, retains `error.type` in internal failed-event evidence, and checks terminal truncated-chunk cooldown through two public requests plus inspect. It preserves raw observations/logs at the requested output path and removes its owned server, mock and scratch. These probes do not establish a live provider failure rate.

所有 stdout/stderr、HTTP/WS 响应、生命周期回执、`mock-requests.jsonl`、退出码与 `summary.json` 独立落盘到 `v4/.appsdk-control/verification/routecodex-v4/evidence/<run-id>/`，与 `scratch` 目录物理分离。

## Cleanup

通过 `trap EXIT` 精确终止本次拉起的 mock 与 `rccv4` supervisor/child PID（零 `pkill`/`killall`），删除本次 `scratch` 目录与 `.current-run-id`，并校验 `evidence/<run-id>/summary.json` 在清理后仍存活。

## Feature 地图

- [features/README.md](features/README.md)
- [features/config-validation.md](features/config-validation.md)
- [features/server-health.md](features/server-health.md)
- [features/managed-restart.md](features/managed-restart.md)
- [features/chat-forwarding.md](features/chat-forwarding.md)
- [features/error-failover.md](features/error-failover.md)
- [features/protocol-matrix.md](features/protocol-matrix.md)
- [features/tool-harvest.md](features/tool-harvest.md)
- [features/routing-and-config-dialect.md](features/routing-and-config-dialect.md)
- [features/protocol-depth-and-compat.md](features/protocol-depth-and-compat.md)
- [features/production-cutover-readiness.md](features/production-cutover-readiness.md)
