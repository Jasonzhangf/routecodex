# Error failover

验证透明代理错误解耦契约：非终态上游 HTTP 500 自动切换、空 HTTP 200 判内部 502 无损切换，以及全部候选均返回 HTTP 429 时绝不向客户端泄露原始 429 状态码或错误正文。

## Sub-features

- `non-final-500-failover` retries from `p1` (HTTP 500) to `p2` (HTTP 200 `FAILOVER_RECOVERED_BY_P2`) and records `p1` then `p2` in `mock-requests.jsonl`.
- `empty-upstream-200-switch` treats empty HTTP 200 from `p1` as internal 502, switches to `p2` (HTTP 200 `EMPTY_RECOVERED_BY_P2`), and preserves health-neutral routing.
- `final-candidate-429-abort` attempts both `p1` and `p2` (both HTTP 429) and aborts client connection cleanly without returning HTTP 429, 200, or upstream 429 body text.

## How to get to it (user POV)

- 为同一 `default` 路由池配置 `p1` 与 `p2` 两个候选 Provider。
- 通过 `POST /v1/chat/completions` 分别触发 `p1` 500、`p1` 空 200 以及 `p1`/`p2` 双 429 场景。

## Driving it with verify-routecodex-v4

Preconditions:

- 受控 Python mock 上游与隔离 `rccv4 server start` 已在回环随机端口启动。

- **Run all M1 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 检查 `evidence/<run-id>/failover-500.body`、`failover-empty.body`、`failover-429-abort.meta`、`failover-429-abort.body` 与 `mock-requests.jsonl`。

## Gotchas

- 必须核对 `mock-requests.jsonl` 中 `p1` -> `p2` 调用顺序，不能只看客户端状态。
- 全耗尽 429 场景中，客户端不得收到 HTTP 429、HTTP 200、任何 Provider 错误正文或伪造成功；非流式耗尽通过中止连接使响应体为空且无 HTTP 429。
- 只能在隔离 mock 上游下执行，禁止触发真实 Provider 限流或计费。
