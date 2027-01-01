# RouteCodex V4 架构与本体蓝图

- 状态：M0 建制蓝图（共识已对齐）
- 落位：`v4/`（独立 Cargo workspace，零侵入 `v3/` 与根 `.appsdk/project.json`）
- 二进制：`rccv4`（与线上 `rccv3` / `rcc` 零冲突）
- 单文件硬上限：全 `v4/` 下任何源码、文档、脚本、配置（排除 `target/` 与 `Cargo.lock`）<= 1000 行，零豁免。

## 1. 目标、保留域与裁剪域

RouteCodex V4 是完全按 AppSDK 治理从零构建的透明代理内核：去掉手写业务控制流、消除内部包装层、严格共享算子、执行过程 SESE 无环 DAG、对象状态允许有环且各自独立建表、核心本体编译期封闭。

### 保留的核心能力域

1. 4 协议透明代理：OpenAI Chat、OpenAI Responses、Anthropic、Gemini 的 JSON 与 SSE（Direct 与 Relay 共用单一主链）。
2. 声明式路由与故障转移：路由分类、池/tier 选路、active key / 亲和 / 冷却与 Error01–06 恢复链。
3. 工具链路与兼容层：tool markup 收割、通用声明式 compat 规则引擎 + 活跃厂商 profile 表、Responses WebSocket。
4. 极简生命周期与 CLI：`rccv4 config check`、`rccv4 ontology inspect`、`rccv4 server start|status|restart|stop`，单一 supervisor + 封闭 `HandoffLease` 托管热重启；可观测性仅留 `/health`、结构化 tracing 日志与内存态 `/_routecodex/inspect`。

### 明确裁剪的能力域

- Admin WebUI/API、多端口 Console、Deploy 控制器
- OAuth 交互登录与自动刷新流程（`~/.rcc/config.toml` 仅接纳静态凭证 `api_key` / `env` / `secret_file`+`secret_key` / 只读 `token_file`，遇 `type = "oauth"` 显式拒绝）
- Hooks sidecar、Agent Memory
- Debug 落盘采样库、持久化统计库
- 动态自学习 `learned_denylist`

## 2. AppSDK 三件套与 9-Crate 物理模块化布局

物理目录严格对应 AppSDK `config / operators / skeleton`，禁止新增 `ports` / `adapters` / `composition` / `facade` / `dto` 包装壳：

| 层次 | Crate | 路径 | 职责与拥有对象 |
|---|---|---|---|
| `config/` | `v4-config` | `v4/config/v4-config` | 配置声明表与 SESE 配置发布电路（兼容 `~/.rcc/config.toml` 核心静态鉴权子集）；拥有 `ConfigManifest` |
| `operators/` | `v4-ontology` | `v4/operators/v4-ontology` | 全仓唯一 `@table:objects`、`@table:relations`、`@table:chips`、10 张独立 `@table:transitions`、共享 `L0` 算子芯片与编译期封闭原语 |
| `operators/` | `v4-protocol` | `v4/operators/v4-protocol` | 从零实现“请求 3 表 + 响应 3 表 + 单一 SSE Transducer”与 tool markup 收割；拥有 `ResponseDelivery` |
| `operators/` | `v4-compat` | `v4/operators/v4-compat` | 通用声明式 compat 规则引擎 + 活跃 profile 表 |
| `operators/` | `v4-router` | `v4/operators/v4-router` | 路由分类、池/tier 展开、目标选择与 active key / 冷却裁决；拥有 `ProviderHealth`、`ActiveKeySlot`（唯一签发线性 `DispatchAuth`） |
| `operators/` | `v4-error` | `v4/operators/v4-error` | Error01–06 封闭错误链；拥有 `ErrorSettlement` |
| `operators/` | `v4-transport` | `v4/operators/v4-transport` | wire 构造、静态凭证读取与上游 HTTP/SSE/WS 驱动（按值消费 `DispatchAuth`）；拥有 `ProviderAttempt` |
| `operators/` | `v4-lifecycle` | `v4/operators/v4-lifecycle` | 单一 supervisor FSM 与代际交接；拥有 `ServerSupervisor`、`HandoffLease` |
| `skeleton/` | `v4-runtime` | `v4/skeleton/v4-runtime` | 唯一 Composition Root、CLI `rccv4`、外部尝试循环与 HTTP/WS 入口；拥有 `RequestExecution`、`WsSession` |
| `tools/` | `v4-ast-gate` | `v4/tools/v4-ast-gate` | 独立 Rust `syn` AST 门禁（不计入三件套业务目录） |

## 3. 严格算子共享铁律（禁止近似重写）

1. L0 底座（优先复用，严禁重写）：直接复用 `pipeline_runtime::operators`（168 个公开基础算子）与唯一 `appsdk-table-engine`；禁止自造本地 `find_rule`、`eval_pla`、`transition_reduce`、`lookup_unique`、`retry_backoff` 或近似扫描辅助函数。
2. L0 域内共享芯片（统一沉降 `v4-ontology`）：跨 >= 2 个模块或电路的纯逻辑必须沉降到 `v4-ontology` 并注册为 `L0` 芯片（`fan-in >= 2`），禁止业务 crate 保留平行私有副本。
3. L1 领域电路（只编排与填表）：业务 crate 只声明领域 `@table:*` 冷策略表并组合 L0 算子。新增算子前先跑 `appsdk dagpipe operators --query <词>` 与 `appsdk catalog search <词>`。
4. 零基线零豁免：`v4/` 不建 `.appsdk/reuse-baseline.json`，禁用行内 `@reuse:waiver`。

## 4. 十个受管 Object 与独立状态表

执行过程必须无环，对象状态允许有环。全部 10 个 Object 在 M0 即登记进 `v4-ontology`，每个 Object 持有唯一独立的 `@table:transitions` 静态表（复用 `pipeline_runtime::operators::fsm::TransitionRow` 与 `fsm::transition_reduce`）：

| # | Object | 唯一 Owner | 状态集合 | 环性 | 独立状态表 ID |
|---|---|---|---|---|---|
| 1 | `ConfigManifest` | `v4-config` | `RawSource -> Parsed -> SchemaValidated -> ResourceRegistryBuilt -> Published \| Rejected` | 无环（单次编译） | `v4.transitions.config_manifest` |
| 2 | `ServerSupervisor` | `v4-lifecycle` | `Stopped -> Starting -> Serving -> Restarting -> Draining -> Serving \| Stopped \| Failed` | 有环 | `v4.transitions.server_supervisor` |
| 3 | `HandoffLease` | `v4-lifecycle` | `Active -> Checkpointed -> Detached -> Reattached -> Active \| Closed \| Expired` | 有环 | `v4.transitions.handoff_lease` |
| 4 | `WsSession` | `v4-runtime` | `Connecting -> Open <-> TurnInFlight -> Closing -> Closed` | 有环 | `v4.transitions.ws_session` |
| 5 | `ProviderHealth` | `v4-router` | `Healthy <-> Degraded <-> CoolingDown -> HalfOpenProbe -> Healthy \| CoolingDown` + `Disabled` | 有环 | `v4.transitions.provider_health` |
| 6 | `ActiveKeySlot` | `v4-router` | `Idle -> Leased -> Idle \| CoolingDown -> Idle` | 有环 | `v4.transitions.active_key_slot` |
| 7 | `RequestExecution` | `v4-runtime` | `Received -> Normalized -> Routed -> Attempting -> Recovering -> Routed \| Committed -> Completed \| TerminalFailed \| Cancelled` | 有环 | `v4.transitions.request_execution` |
| 8 | `ProviderAttempt` | `v4-transport` | `Authorized -> WireBuilt -> InFlight -> BufferedSuccess \| UpstreamHttpError \| TransportError \| Cancelled -> Released` | 无环 | `v4.transitions.provider_attempt` |
| 9 | `ResponseDelivery` | `v4-protocol` | `RawBuffered -> CompatAdjusted -> Normalized -> ToolHarvested -> Deliverable \| RefillRequested \| Empty502 \| ProcessError599`; `Deliverable -> Streaming <-> Streaming -> FrameCommitted \| StreamAborted` | 有环 | `v4.transitions.response_delivery` |
| 10 | `ErrorSettlement` | `v4-error` | `Err01SourceRaised -> Err02Classified -> Err03TargetLocalAction -> Err04TargetExhaustion -> Err05ExecutionDecision -> RecoverNextAttempt \| Err06TerminalProjected` | 无环 | `v4.transitions.error_settlement` |

编译期封闭契约：上述 10 个 Object 状态容器与线性 `DispatchAuth` 全部字段私有、无 `Deserialize`、无 `Default`；仅 owner 芯片可签发或构造；`ProviderId` / `ServerId` / `RequestId` / `AttemptId` 为 Smart Constructor，入口一次性拒绝空串与路径穿越字符。

## 5. 五条严格 SESE 无环执行 DAG

全部执行链采用 `#[appsdk_chip_compiler::compile_chips(typed)]` + `StaticChain::bind_chips` 编译期强类型单源单汇电路，由 `chip-netlist` 直接从源码生成网表与四维视图，不再维护手写 `.graph.json`：

1. `ConfigPublishDag`：`ConfigRawSource` -> `Result<ConfigManifest, ConfigError>`（M0 落地）
2. `RequestPrepareDag`：`(ClientRequest, ConfigManifest, HealthSnapshot)` -> `(WireRequest + DispatchAuth) | Error01Source`（M1）
3. `ResponseSettleDag`：`(RawUpstreamResponse, AttemptContext)` -> `DeliverableFrames | RefillSignal | Error01Source`（M1–M2）
4. `ErrorAdjudicateDag`：`(Error01Source, AttemptContext)` -> `RecoverNextAttempt | SealedError06`（M1）
5. `LifecycleStepDag`：`(ServerSupervisor, ControlOp)` -> `(NextSupervisorState, ProcessEffectPlan)`（M3）

Direct 与 Relay 共用同一条 `RequestPrepareDag` / `ResponseSettleDag` 主链与同一 SSE 状态机，仅在投影/改写节点经模式 LUT 查表分派。重试与续轮严格发生在 DAG 之外，由 `v4-runtime` 驱动对应 Object 的 `@table:transitions` 状态迁移后发起新一次 DAG 执行。

## 6. Day-1 四道硬机器门禁

1. `appsdk verify v4`：目录三件套、实证验证技能与零债务 `check_reuse`。
2. `table_tool.py check-standard --root v4 --strict` 与 `table_tool.py audit --root v4 --live --check-code --strict`：10 类正名表、零包装壳、零绕表读写。
3. `chip-netlist build --root v4 --strict --require-registry --enforce-reuse --enforce-zero-branch`：唯一 `@table:chips`、`L0` 扇入 >= 2、零 `1-chip` 空壳、零空冷输入 `()`、零手写控制流。
4. `v4-ast-gate --root v4`：
   - 全文件 <= 1000 行（零豁免）；
   - `config/`、`operators/`、`skeleton/` 非 shell `.rs` 文件 100% 标记 `// @chip:circuit-pure` 且 AST 零 `if`/`match`/`for`/`while`/`loop`/`.iter().find|any|position`；
   - 10 大 Ontology 本体与 `DispatchAuth` 私有字段、无 `Deserialize`/`Default`；
   - 跨函数 AST/Token 指纹查重（>= 12 token 且 Jaccard >= 0.75 阻断）+ 禁用本地重实现函数名。

## 7. 里程碑路线（M0 -> M6）

- [x] M0（PR #1110）：独立 worktree、蓝图、`v4/` 9-crate 骨架、10 个 Object 与独立状态表、`v4-ast-gate` 四道门禁、`v4-config` SESE 配置发布电路与 `rccv4 config check` / `rccv4 ontology inspect` 隔离实证。
- [x] M1（PR #1112）：OpenAI Chat 单协议 JSON + SSE SESE 主链与 `v4-router` / `v4-error` / `v4-transport` 故障转移闭环。
- [x] M2（PR #1113）：Responses / Anthropic / Gemini 3+3 表映射、单一 SSE Transducer、tool markup 收割、`v4-compat` 与 Responses WebSocket。
- [x] M3（PR #1115）：`v4-lifecycle` 单一 supervisor + 封闭 `HandoffLease` 托管热重启、全部 7 项隔离黑盒实证与 `rccv4 server start|serve|status|restart|stop` 闭环。
- [x] M4（PR #1116）：V2/V3 配置方言与 `provider/*/config.v2.toml` 目录加载、`routes.main`+`routes.sub` 自动合成 `default` 池、意图分类路由（视觉/文本）、会话亲和与失败切换、多静态 Key 轮询与 8 项隔离实证。
- [x] M5（已合入）：推理/思考保真与 reasoning-only `Empty502`、`refusal`/`content_filter` 交付、4 协议多模态与历史图片文本降级、`previous_response_id` 续轮与单次有界 refill、8 个生产 compat profile + 双向自定义工具/命名空间还原、全 4 协议上游 SSE 折叠、自定义 provider header 透传与 9 项隔离实证（`/health` `v4-m5`）。
- [x] M6（已合入）：生产切流就绪度——多端口并发 `enabled_servers` 与共享 `HealthStore`/`ContinuationStore`、分离式 `rccv4 start|restart|stop|status|watch` CLI（兼容既有 `server *` 子命令）、`GET /v1/models`、`POST /v1/images/generations`、`UpstreamStreamMode` 驱动的 Direct 增量 SSE 透传与预提交空流 `Empty502` 切换、Anthropic `x-api-key`+`anthropic-version` / Gemini `x-goog-api-key` 鉴权头、作用域 `secretFile` key 句柄发现与按 Provider 匹配、`turn_route_split` 路由偏好、`residence_timeout_ms` 超时兜底、脱敏 1 行 JSON 访问日志与 10 项隔离实证（`/health` `v4-m6`）。
- [ ] M7（进行中/收口）：Compat 净化与 7777 金丝雀就绪——`v4-compat` 新增 `strip_foreign_encrypted_content` 与 `normalize_responses_function_tools`，`v4-error` 扩展上游 `400`/`422` 可恢复切换（`RequestInvalid` 仍 400 终态），`v4-router` 新增 per-`(provider, key_alias)` 与 per-`(provider, model)` 冷却表及 401/403 兄弟 Key 立即切换，`v4-transport` 扩展 Responses `custom_tool_call` / `output_item` 可交付判定与 SSE 折叠，`v4-lifecycle` / `v4-runtime` 支持 `--port <PORT>` + `ROUTECODEX_V4_ONLY_PORT` 单端口过滤（可选中 `enabled = false` 的 server 并跨热重启传播）与 `/health` `v4-m7`。
