# RouteCodex V4 Verification Map

M0–M7 覆盖 `rccv4` 公开 CLI 配置发布电路、V2/V3 方言与 `provider/*/config.v2.toml` 目录加载、10 本体表/15 芯片巡检、HTTP 服务健康检查（`v4-m7`）、多端口与 `--port` 单端口分离式 supervisor 托管生命周期（`start`/`status`/`watch`/`restart`/`stop`，支持 `enabled = false` 金丝雀条目并跨热重启传播 `ROUTECODEX_V4_ONLY_PORT`）、`GET /v1/models`、`POST /v1/images/generations`、四协议矩阵（Direct/Relay + JSON/SSE）、上游增量 SSE 透传与预提交 `Empty502` 切换、Responses `encrypted_content` 剥离与嵌套函数工具归一化、per-key 与 per-model 冷却隔离及 401 兄弟 Key 立即切换、协议鉴权头（`Bearer` / `x-api-key` + `anthropic-version` / `x-goog-api-key`）、`turn_route_split`、`compat_profile` 规则引擎与双向工具命名空间还原、`<tool_call>` 泄露收割、Responses WebSocket 双轮往返、`previous_response_id` 续轮、推理保真与 reasoning-only `Empty502`、非视觉图片降级、全 4 协议上游 SSE 折叠、自定义 provider headers、意图路由分类、会话亲和与多 Key 轮询以及透明代理错误切换/耗尽中止。全部测试运行在隔离 `HOME`、`--state-dir`、随机回环端口与临时目录中，不读写 `~/.rcc/config.toml`、`~/.rccv4` 且不触碰 `4444`/`7777`/`10000`。

## Features

- [config-validation.md](./config-validation.md)：合法多协议静态配置通过、未知协议拒绝、缺 default/空 tier 拒绝、`oauth` 刷新拒绝、`ontology inspect` 返回 10 对象与独立状态表清单。
- [server-health.md](./server-health.md)：`GET /health` 返回 `v4-m7` 健康状态（含 `generation`、`supervisor_pid`、`server_id`、`port`），`GET /_routecodex/inspect` 返回 10 本体对象与实时 Provider 健康快照。
- [managed-restart.md](./managed-restart.md)：`rccv4 server start|status|restart|stop` 托管生命周期、`SIGUSR1` 热重启（`generation` 1 -> 2 且 `supervisor_pid` 不变）、重启后请求成功与干净停机。
- [chat-forwarding.md](./chat-forwarding.md)：`POST /v1/chat/completions` 非流式 JSON 与 `stream: true` SSE（以 `data: [DONE]` 终止）转发及 `mock-requests.jsonl` 捕获核验。
- [error-failover.md](./error-failover.md)：`p1` HTTP 500 切 `p2`、`p1` 空 200 判内部 502 切 `p2`、双 429 全耗尽中止连接且不泄露原始 429 状态或正文。
- [protocol-matrix.md](./protocol-matrix.md)：`/v1/responses`（JSON/SSE/WS 双轮）、`/v1/messages`（JSON/SSE）、`/v1beta/models/m1:generateContent`（JSON）、跨协议 `Relay` 与 `deepseek_console` `compat_profile` 核验。
- [tool-harvest.md](./tool-harvest.md)：上游泄露 `<tool_call><invoke ...>` 剥离并收割为结构化 `tool_calls` 与 `finish_reason == "tool_calls"`。
- [routing-and-config-dialect.md](./routing-and-config-dialect.md)：`provider/*/config.v2.toml` 目录方言、`use` 短引用、`routes.main`+`sub` 自动合成 `default`、`interfaces` 覆盖、视觉请求分类、会话亲和与失败切换以及多静态 Key 轮询。
- [protocol-depth-and-compat.md](./protocol-depth-and-compat.md)：reasoning-only `Empty502` 与推理透传、`previous_response_id` 续轮、非视觉图片占位降级、生产 compat profile 与双向命名空间还原、Responses/Anthropic/Gemini 上游 SSE 折叠以及自定义 provider header 透传。
- [production-cutover-readiness.md](./production-cutover-readiness.md)：多端口与 `--port` 单端口（含 `enabled = false` 金丝雀）分离式 `rccv4 start|status|watch|restart|stop`、`GET /v1/models`、上游增量 SSE 透传与空流 `Empty502` 切换、Responses 密文剥离与工具归一化、401 兄弟 Key 冷却切换、Anthropic/Gemini 协议鉴权头、`POST /v1/images/generations`、`turn_route_split` 与脱敏 1 行 JSON 访问日志。
