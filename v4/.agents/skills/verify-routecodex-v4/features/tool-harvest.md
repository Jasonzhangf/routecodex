# Tool call leak harvesting

当上游 `200` 响应在文本 `content` 中泄露 `<tool_call><invoke name="..."><parameter name="...">...</parameter></invoke></tool_call>` 标记时，RouteCodex V4 会在 `v4-protocol` 的 `routecodex.v4.protocol.harvest_tools` SESE 电路中剥离泄露文本并收割为结构化 `tool_calls`（`finish_reason: "tool_calls"`）；畸形或未闭合的 `<tool_call>` 泄露则判为 `Empty502` 进入透明故障恢复。

## Sub-features

- `tool-harvest-structured` strips leaked `<tool_call><invoke name="get_weather"><parameter name="city">SF</parameter></invoke></tool_call>` tags from assistant content and emits structured `tool_calls` with `finish_reason == "tool_calls"`.

## How to get to it (user POV)

- 向 `POST /v1/chat/completions` 发送触发 mock 上游返回泄露 `<tool_call>` XML 的请求。
- 检查返回 JSON 中 `choices[0].message.tool_calls` 与 `choices[0].finish_reason`。

## Driving it with verify-routecodex-v4

Preconditions:

- 受控 Python mock 上游与隔离 `rccv4 server start` 已在回环随机端口启动。

- **Run all M2 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/tool-harvest.body` 与 `tool-harvest.meta`。

## Gotchas

- `content` 中不得残留 `<tool_call>` 或 `<invoke>` 标签。
- `tool_calls[0].function.arguments` 为合法 JSON 字符串（包含 `{"city": "SF"}`）。
