# Tool harvest

验证 `routecodex-unprefixed-invoke-tool-harvest` 活跃需求契约：上游正文泄露的工具控制标记被剥离并收割为目标协议原生工具调用终态。

## Sub-features

- `strip-leaked-markup`：客户端可见 `choices[0].message.content` 不残留 `<tool_call>` 或 `<invoke` 标签。
- `harvest-native-tool-call`：结构化收割出 `choices[0].message.tool_calls[0]`，`function.name == "read_file"` 且 `arguments` JSON 包含 `"path": "README.md"`。
- `tool-call-finish-reason`：`choices[0].finish_reason` 投影为 `"tool_calls"`。

## How to get to it (user POV)

- 使用配置了 `compatibilityProfile = "chat:glm"` 的 Provider，让上游在 `reasoning_content` 中返回 `<tool_call><invoke ...>` 文本。
- 向公开 `POST /v1/chat/completions` 发送带 `tools` 声明的请求，检查响应中的 `tool_calls` 与 `finish_reason`。

## Driving it with verify-routecodex

- 运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive tool-harvest`，退出码为 `0`。
- 核对证据目录 `tool-harvest/` 下的 `response.json` 与 `result.txt`。

## Gotchas

- 当前公开入口收割路径要求配置 `compatibilityProfile = "chat:glm"`，且标签文本来自 `reasoning_content`，不是普通 `content`。
- 必须同时验证可见文本不残留 `<tool_call>` / `<invoke`，以及 `finish_reason = "tool_calls"`。
- 该 Feature 不证明未配置 `chat:glm` 的其他 Provider 会执行同类收割。
