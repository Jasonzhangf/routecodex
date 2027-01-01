---
name: verify-routecodex-v4
description: "RouteCodex V4 隔离实证验证：以独立 HOME、state-dir、临时目录与随机回环端口通过 rccv4 CLI、HTTP/SSE 与 WebSocket 入口验证配置校验与 V2/V3 provider 目录方言、15 芯片/10 本体表巡检、/health（v4-m5 + generation + supervisor_pid）、托管热重启与停机、四协议矩阵（Direct/Relay）、compat_profile 字段变换与双向命名空间还原、tool_call 泄露收割、Responses WS 双轮往返、previous_response_id 续轮、推理保真与 reasoning-only Empty502、非视觉图片降级、全 4 协议上游 SSE 折叠、自定义 provider header 透传、意图路由（视觉/合成默认池）、会话亲和与失败切换、多 Key 轮询及错误切换与 429 全耗尽中止，精确清理 PID 与 scratch 后保留证据。"
---

# RouteCodex V4 隔离实证验证

一键执行：`bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`

## Launch

创建隔离 `HOME` 与 `v4/build-control/temp/run-<id>`，构建或定位 `rccv4` 候选二进制并写入 `binary-identity.txt`。

## Doctor

只读核验候选二进制可执行、隔离目录不指向生产 `~/.rcc`、`/tmp` 或 `4444`/`7777`，并输出 `doctor.json`。

## Drive

1. 通过公开 CLI 驱动 `rccv4 config check -c <file>` 与 `rccv4 ontology inspect`，覆盖合法配置、`oauth` 拒绝、未知协议拒绝、缺失 `default` 路由池拒绝与 10 对象清单检查。
2. 在空闲回环端口启动受控 Python mock 上游与隔离托管 `rccv4 server start -c <cfg> --state-dir <scratch>/state`，通过公开 CLI、HTTP/SSE 与 WebSocket 入口驱动：
   - `GET /health`（`version == "v4-m5"`, `generation == 1`, `supervisor_pid > 0`）与 `GET /_routecodex/inspect`
   - `rccv4 server status --state-dir <scratch>/state`（`alive == true`, `generation == 1`）
   - `POST /v1/chat/completions` JSON 与 `stream: true` SSE（校验 `data: [DONE]`）
   - `POST /v1/responses` JSON 与 SSE（`event: response.completed`）、`POST /v1/messages` JSON 与 SSE（`message_stop`）、`POST /v1beta/models/m1:generateContent` JSON 及跨协议 `Relay` 转发
   - `compat_profile = "deepseek_console"` 裁剪 `/store` 并重命名 `/max_completion_tokens` -> `/max_tokens`
   - `<tool_call><invoke name="get_weather"><parameter name="city">SF</parameter></invoke></tool_call>` 泄露收割为结构化 `tool_calls`
   - `GET /v1/responses` WebSocket 双轮 JSON 往返（`scripts/ws_probe.py`）
   - `rccv4 server restart --state-dir <scratch>/state`（`generation == 2`, 同 `supervisor_pid`），校验重启后 `GET /health` 与 `POST /v1/chat/completions` 均成功
   - `rccv4 server stop --state-dir <scratch>/state`（干净退出且 supervisor PID 终止）
   - `p1` HTTP 500 -> `p2` 200、`p1` 空 200 -> 内部 502 -> `p2` 200、`p1`/`p2` 双 429 全耗尽中止连接（不泄露 HTTP 429 或原始错误正文）。
3. 使用 `<scratch>/dialect/config.toml` 与同级 `provider/{p_main,p_sub,p_img}/config.v2.toml` 验证 M4 方言与路由闭环：
   - `dialect-provider-dir`：`use = "p_main.m1"`、`routes.main` + `routes.sub` 自动合成 `default`、`interfaces.alt` 覆盖与 dict `models`（`supportsVision = true`）
   - `route-classify-image`：`image_url` 请求路由到 `p_img`，纯文本请求路由到 `p_main`（经 `p_main_alt` 接口覆盖）
   - `session-affinity`：连续两次带 `x-session-id: sess-42` 请求命中同一 Provider 与静态 Key；遇 500 时清 pin 并切换到 `p_sub`
   - `multi-key-rotation`：无 session pin 的连续请求在 `Bearer sk-k1` 与 `Bearer sk-k2` 间轮询。
4. 使用 `scripts/verify_m5.py` 与扩展 `mock_upstream.py` 验证 M5 协议深度与兼容闭环：
   - `reasoning-empty-502-and-passthrough`：reasoning-only HTTP 200 判内部 `Empty502` 切换 `p2`，带正文+推理响应原样透传
   - `previous-response-continuation`：`previous_response_id` 双轮 Relay 续接保留首轮历史
   - `non-vision-image-fallback`：非视觉候选回退时历史图片降级为 `[historical image omitted]`
   - `compat-profiles-and-namespace-roundtrip`：生产 compat profile 与双向工具/命名空间还原
   - `upstream-sse-folding-matrix`：上游 Responses、Anthropic、Gemini SSE 折叠保真
   - `custom-provider-headers`：自定义静态 provider 请求头透传至 mock 上游。

## Evidence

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
