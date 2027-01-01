# Protocol depth, continuation, compat parity, and transport fidelity

用户可以在四协议透传中保留推理/思考与拒答内容、对仅含推理的空 200 自动判为 `Empty502` 切换候选、通过 `previous_response_id` 完成跨轮 Relay 续接、在非视觉回退时降级历史图片为文本占位、使用生产 compat profile 与双向工具命名空间还原、折叠上游 Responses/Anthropic/Gemini SSE，并向 Mock 上游透传自定义 provider 请求头。

## Sub-features

- `reasoning-empty-502-and-passthrough` treats reasoning-only HTTP 200 responses as internal `Empty502` failover while preserving reasoning/thinking alongside visible text or tool calls.
- `previous-response-continuation` persists bounded turn history keyed by `response_id` and binds `previous_response_id` on turn 2 in Relay mode.
- `non-vision-image-fallback` rewrites historical image parts into `[historical image omitted]` when a vision request falls back to a non-vision candidate.
- `compat-profiles-and-namespace-roundtrip` exercises production compat profiles and bidirectional custom-tool/namespace sanitization and restoration on responses.
- `upstream-sse-folding-matrix` folds upstream OpenAI Responses, Anthropic Messages, and Gemini SSE responses into canonical completion payloads without dropping reasoning or tool calls.
- `custom-provider-headers` forwards configured static provider headers while preserving reserved wire headers.

## How to get to it (user POV)

- 编写带 `headers`、`compat_profile` 与多候选路由的隔离配置，通过 `rccv4 server start -c <config.toml> --state-dir <dir>` 启动服务。
- 通过 `POST /v1/chat/completions`、`POST /v1/responses`、`POST /v1/messages` 与 `POST /v1beta/models/m1:generateContent` 触发上述 M5 场景并观测返回与 `mock-requests.jsonl`。

## Driving it with verify-routecodex-v4

Preconditions:

- `verify-v4.sh launch` 与 `verify-v4.sh doctor` 已完成隔离 `HOME`、`scratch` 与候选二进制校验。
- 隔离 `mock_upstream.py` 已在空闲回环端口启动并记录 `mock-requests.jsonl`。

- **Run all M5 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/m5-*.body`、`m5-*.meta`、`mock-requests.jsonl` 与 `summary.json`。

## Gotchas

- `ContinuationStore` 为有界内存 FIFO 存储（默认上限 256 条），重启后会清空，不落盘。
- 自定义 provider header 不会覆盖 `content-type`、`content-length`、`host`、`transfer-encoding`、`connection`，且当已配置 `api_key` 时不会覆盖 `authorization`。
- `reasoning-only` 且无正文、无 `tool_calls`、无 `refusal`、非 `content_filter` 的 HTTP 200 仍判 `Empty502`。
