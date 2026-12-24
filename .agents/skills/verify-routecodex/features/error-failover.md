# Error failover

验证 `routecodex-client-provider-error-decoupling` 活跃需求契约：客户端与 Provider 错误解耦、空响应判内部 502 切换以及最后候选真实 HTTP 错误透传。

## Sub-features

- `non-final-500-failover`：首选 `p1` 返回 HTTP 500 时，错误不泄露给客户端，立即切换至第二候选 `p2` 并返回 HTTP 200 `FAILOVER_RECOVERED_BY_P2`，`mock-requests.jsonl` 记录 `p1` 与 `p2` 依次被调用。
- `empty-upstream-200-switch`：首选 `p1` 返回 HTTP 200 空正文 `""` 时，代理判为内部 502 并切换至 `p2`，返回 HTTP 200 `EMPTY_RECOVERED_BY_P2`。
- `final-candidate-429-passthrough`：`p1` 与最后可尝试候选 `p2` 均返回真实 Provider HTTP 429 时，在完整尝试 `p1` 和 `p2` 后向客户端透传 `p2` 的真实 HTTP 429 状态与正文。

## How to get to it (user POV)

- 在配置中为同一模型声明多候选路由，并让首选候选返回 HTTP 500、空 HTTP 200 或 HTTP 429。
- 经公开 `POST /v1/chat/completions` 发送请求，观察客户端收到的状态码与恢复内容。

## Driving it with verify-routecodex

- 运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive error-failover`，退出码为 `0`。
- 核对证据目录 `error-failover/` 下的响应文件、`mock-requests.jsonl` 与 `result.txt`。

## Gotchas

- 必须核对 `mock-requests.jsonl` 中 `p1` 与 `p2` 的调用顺序，不能只检查客户端最终状态码。
- 最后候选的真实 HTTP 429 必须原样透传，不能伪造为 200 或内部错误。
- 只能在隔离 mock 上游下执行，避免触发真实 Provider 限流或计费。
