# RouteCodex V4 Verification Map

M0/M1 覆盖 `rccv4` 公开 CLI 配置发布电路、10 本体表巡检、HTTP 服务健康检查、OpenAI Chat JSON/SSE 转发与透明代理错误切换/耗尽中止。所有测试运行在隔离 `HOME`、随机回环端口与临时目录中，不读写 `~/.rcc/config.toml` 且不触碰 `4444`/`7777`。

## Features

- [config-validation.md](./config-validation.md)：合法多协议静态配置通过、未知协议拒绝、缺 default/空 tier 拒绝、`oauth` 刷新拒绝、`ontology inspect` 返回 10 对象与独立状态表清单。
- [server-health.md](./server-health.md)：`GET /health` 返回 `v4-m1` 健康状态，`GET /_routecodex/inspect` 返回 10 本体对象与实时 Provider 健康快照。
- [chat-forwarding.md](./chat-forwarding.md)：`POST /v1/chat/completions` 非流式 JSON 与 `stream: true` SSE（以 `data: [DONE]` 终止）转发及 `mock-requests.jsonl` 捕获核验。
- [error-failover.md](./error-failover.md)：`p1` HTTP 500 切 `p2`、`p1` 空 200 判内部 502 切 `p2`、双 429 全耗尽中止连接且不泄露原始 429 状态或正文。
