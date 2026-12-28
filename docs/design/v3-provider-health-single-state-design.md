# V3 Provider Health Single-State Single-Table Design

状态：implemented and merged（PR #986 single-state engine；PR #989 legacy cleanup；main `aa6946e300`）
日期：2026-12-27
分支：`refactor/provider-health-single-state-20261227`
Owner crate：`routecodex-v3-provider-responses`（health state/table/persistence）
相关错误边界：`routecodex-v3-error`、`routecodex-v3-runtime`、`routecodex-v3-target`、`routecodex-v3-admin`

## 1. 结论

Provider 健康不再维护多套并行策略。运行时只存在一份 provider health 状态存储、一套四态状态机和一张全量故障处置表：

- **一个状态**：每条 provider 身份记录只在 `Healthy / Cooling / Probing / Blocked` 中取一个状态；
- **一张表**：所有 provider 侧失败先归一化为 `FailureKind`，再由唯一处置表同时决定请求重试/切换、健康迁移、作用域、退避参数和最终投影；
- **一个恢复机制**：`Cooling` 到期进入 `Probing`，由第一个真实业务请求独占一次 half-open trial；成功恢复 `Healthy`，失败按表行指数退避；
- **一个配置开关**：用户配置只保留 `provider.health.enabled`，其余健康与故障处置参数全部来自内置表；
- **一次切换**：单个 PR 内完成新状态/新表的接入、所有消费者迁移和旧健康实现删除，不保留双轨、影子写入或 feature flag。

本设计取代旧的多状态表、健康分/EWMA、stage1/stage2、provider correlation、probe ladder、advisory probe、独立 session cooldown、独立 auth-key cooldown、独立 `global_cooldown` 协调器，以及 `error.provider_error_action_policy` 的 health/disposition path DSL。

## 2. 当前实现问题

当前健康相关核心实现约 9,200 行，另叠加 runtime failure policy、target 选路和管理端策略。`V3ProviderHealthState` 同时持有：

- `consecutive_failures`
- `cooldowns`
- `auth_key_cooldowns`
- `provider_cooldown_probes`
- `adaptive_history`
- `provider_correlations`

外部还有独立的 `V3ProviderCooldownCoordinator`、`internal.toml [health_policy]`、`error.provider_error_action_policy`、手动 cooldown 持久化、后台 rescue probe、advisory probe、admin patrol/probe。它们对同一个问题给出多套重叠答案：该身份当前是否可用、失败如何计数、何时冷却、如何恢复、是否切换候选。

本次重构以“一个状态回答所有可用性判断、一张表回答所有 provider 故障处置”为唯一方向，不保留旧字段用于兼容。

## 3. 状态模型

### 3.1 身份与作用域

状态 key 以 provider-key-model 为原子：

```text
HealthKey {
    provider_id,
    interface_id,
    auth_alias: Option<String>,
    model_id: Option<String>,
    session: Option<SessionScope>,
}
```

- 无 `session` 的记录是 provider-key-model 父行；更宽的 provider/interface 约束在同一状态存储中以父级行表达。
- 带 `session` 的记录是同一存储中的 session 维度行。
- 读取时先解析父行，再应用 session 行。
- **父行始终是硬约束；session 行只能在父行允许时叠加更严格的 `Cooling` 或 `Blocked`，不能把父行的约束覆盖为 `Healthy`。**
- `auth_alias=None` / `model_id=None` 的父级约束命中时，所有更具体子行都必须受其限制。

### 3.2 唯一状态枚举

```rust
enum ProviderHealthState {
    Healthy,
    Cooling {
        until_ms: u64,
        failure_kind: FailureKind,
        streak: u32,
        backoff_level: u32,
    },
    Probing {
        failure_kind: FailureKind,
        streak: u32,
        backoff_level: u32,
        trial: Option<TrialOwnership>,
    },
    Blocked {
        source: Manual | AutoUntilRestart,
        failure_kind: Option<FailureKind>,
        reason: String,
    },
}
```

约束：

- 一条记录只保留一个 active `FailureKind`、一个连续失败计数 `streak` 和一个 `backoff_level`。
- 失败类型变化时重置 `streak` 与 `backoff_level`。
- 普通成功清除当前 active failure kind、streak 与退避等级；它不能绕过仍有效的 `Blocked`。
- 不存在 `Degraded`、`Warning`、score、EWMA、cooldown stage 或 policy streak 字段。
- `provider.health.enabled = false` 是配置投影，不写入运行状态；它使该 provider 始终可用且不产生自动健康变更。

### 3.3 状态迁移

```text
Healthy
  │ 表行 health = count_cooldown 且达到阈值
  ▼
Cooling { until_ms }
  │ until_ms 到期
  ▼
Probing
  ├─ 首个真实业务请求取得 trial → 请求成功 → Healthy
  │                                  └→ 请求失败 → Cooling（按该 FailureKind 行升级退避）
  ├─ 请求取消/未 dispatch → 释放 trial，保持 Probing
  └─ 无真实流量 → 保持 Probing，不后台发探测

Healthy / Cooling / Probing
  │ 表行 health = block（Auth / QuotaBilling）
  ▼
Blocked { source: AutoUntilRestart }

任意非 Blocked 状态
  │ 管理员手动封锁
  ▼
Blocked { source: Manual }
  │ 管理员解除 / 配置变更
  ▼
Healthy
```

- `Cooling` 到期后进入 `Probing`；第一个真实业务请求原子取得唯一 trial permit，其他并发请求跳过该记录并选择其他候选。
- 试探失败按对应 `FailureKind` 行的指数退避进入新的 `Cooling`；试探成功清除失败历史并回到 `Healthy`。
- **没有后台 half-open probe loop，没有 probe ladder，没有 advisory probe；后台诊断 probe 永远不改变健康状态。**
- `Auth`、`QuotaBilling` 自动 `Blocked` 只持续到进程重启（`AutoUntilRestart`），不跨重启持久化。
- 人工 `Blocked(source = Manual)` 持久化，直到人工清除或配置变更。

### 3.4 持久化与重启

- 新状态文件使用独立 schema v1。
- 持久化内容：`Cooling`、`failure_kind`、`streak`、`backoff_level`、人工 `Blocked`。
- 进程启动时：
  - `Cooling` 恢复其绝对 `until_ms`（已过期则按到期处理进入 `Probing`）；
  - `Probing` 退化为 `Cooling` 等待重新到期，不恢复任何 in-flight trial 所有权；
  - 人工 `Blocked` 保留；
  - `AutoUntilRestart` 不恢复，重启后视为 `Healthy`（除非重新命中失败）。
- 不迁移旧 `global_cooldown` / 旧 health persistence / 旧 schema：新 schema 启动不读取旧文件，旧人工封锁也清空，必要时由管理员重新下发。

## 4. 归一化失败类型

所有 provider 侧失败在进入处置表前归一化为七类 `FailureKind`：

```rust
enum FailureKind {
    Auth,
    QuotaBilling,
    RateLimit,
    TransientTransport,
    ProviderServer,
    ProviderSemantic,
    HealthNeutral,
}
```

- `Auth`：401，以及已确认的鉴权/权限/API key 失败。
- `QuotaBilling`：402、`insufficient_quota`、账户/计费/额度硬失败。
- `RateLimit`：429 及等价限流响应。
- `TransientTransport`：连接失败、首字节前超时、传输中断等可恢复传输错误。
- `ProviderServer`：500/502/503/504-599 等上游服务端可恢复失败。
- `ProviderSemantic`：上游 2xx 但响应契约/语义不成立（含截断、结构非法、语义拒绝等 provider 侧问题）。
- `HealthNeutral`：provider 侧观察但不得改变健康状态的错误；它仍保留在表的完整枚举中。
- 非 provider 错误（客户端 malformed、client disconnect/abort、followup/control 等）**不进入处置表**，继续由现有 Error06/abort 边界原样处理，不误重试、不误投影、不写 provider health。
- 客户端断开、取消、健康观测自身错误永远 health-neutral。

## 5. 唯一故障处置表

### 5.1 表结构

`ProviderFailureDispositionTable` 按 `FailureKind` 穷举分行，每行由独立字段组合：

```rust
struct FailureDispositionRow {
    kind: FailureKind,
    attempt: AttemptPolicy,          // mode: reselect | retry_same | project, max_attempts, backoff_ms
    health: HealthPolicy,            // ignore | count_cooldown | block
    scope: HealthScope,              // self | parent | session
    cooldown: CooldownPolicy,        // base_ms, multiplier, max_ms
    projection: ProjectionPolicy,    // reason_code
}
```

- 表为编译期/测试期穷举校验：每个 `FailureKind` 恰好一行，不允许缺行、重复或歧义。
- 表的查询结果就是唯一处置结果，调用方不得再根据 raw HTTP status、policy DSL、adapter 私有常量或健康分二次推导。
- 普通可重试 provider 失败的默认请求策略：先切换候选（`reselect`），`max_attempts = 1`，`backoff_ms = 0`；候选耗尽后按现有透明代理边界投影 `provider_failure`。只有明确表行才允许 `retry_same`。
- 表不改变透明代理合同：Provider HTTP 错误与业务响应继续严格区分；错误状态、SSE 终态/取消语义和真实响应透传边界保持现有合同。

### 5.2 首版基线

| FailureKind | attempt | health | scope | cooldown | projection |
| --- | --- | --- | --- | --- | --- |
| Auth | reselect once | block | self/parent as identity | none | provider_failure |
| QuotaBilling | reselect once | block | self/parent as identity | none | provider_failure |
| RateLimit | reselect once | count_cooldown | self/parent | threshold 1; 15s × 2 → max 1h | provider_failure |
| TransientTransport | reselect once | count_cooldown | self/parent | threshold 3; 5s × 2 → max 5m | provider_failure |
| ProviderServer | reselect once | count_cooldown | self/parent | threshold 3; 10s × 2 → max 10m | provider_failure |
| ProviderSemantic | reselect once | count_cooldown | self/parent | threshold 3; 30s × 2 → max 30m | provider_failure |
| HealthNeutral | row-specific; never health mutation | ignore | self | none | preserve existing boundary |

说明：

- `Auth` / `QuotaBilling` 首次命中即进入 `Blocked(AutoUntilRestart)`，不进入 half-open。
- 其余四类 provider 失败按表行阈值计数后进入 `Cooling`，到期后 `Probing` 单次试探；失败按表行 `base_ms × multiplier^(backoff_level)` 升级并封顶。
- 表中 `scope = session` 仅表示可叠加 session 维度的更严格状态；父行始终先作为硬约束。
- `HealthNeutral` 的具体投影/attempt 行为按边界类型保留原合同，不允许改健康状态。

## 6. 配置与外部接口

### 6.1 用户配置面

只保留：

```toml
[providers.<id>.health]
enabled = true
```

删除或拒绝新增/旧的健康调参字段：

- `provider.health.failure_threshold`
- `provider.health.cooldown_ms`
- `provider.health.probe_interval_ms`
- `provider.health.advisory_probe`
- `internal.toml [health_policy]` 全部数值
- `error.provider_error_action_policy` 及 `provider_error_default_path` 的 health/disposition path DSL

阈值、时长、退避、scope、attempt、projection 全部由唯一内置表定义。配置校验必须 fail-fast，不静默忽略旧字段。

### 6.2 管理端与诊断

- 保留现有管理端读取接口和 `cooldown-pool` 手动操作 API 路径，但底层全部读写唯一状态存储。
- 手动加锁 → `Blocked { source: Manual }`；手动解锁 → 清除人工 `Blocked`；操作仍需返回明确错误，不静默成功。
- 手动 probe 入口保留为诊断；**所有诊断 probe / admin patrol / L1-L3 probe 结果只读，不修改健康状态。**
- 观测/WebUI 投影从唯一状态存储生成 `cooling / probing / blocked / healthy` 与 `failure_kind/streak/cooldown_until_ms` 等只读视图。
- 管理端/诊断路径不得成为第二个健康 owner，也不得绕过状态机直接写 cooldown/probe 表。

## 7. 模块边界与删除范围

### 7.1 Owner 与允许路径

- 唯一状态/表/持久化 owner：`v3/crates/routecodex-v3-provider-responses/src/health/**`（新单模块实现）。
- Runtime 只通过 `V3ProviderHealthStore` / `V3ProviderFailureRuntimeHealth` 的 typed API 读取投影和记录观察；不得自行维护第二份健康状态或按 status 重新推导策略。
- Target 只读 scheduling/availability projection，不得写 health。
- Admin 只通过 health owner 的只读投影/手动操作 API，不得直接读写状态文件。
- 非 provider 错误边界留在 `routecodex-v3-error` 与现有 Error06/abort owner；健康表不接管它们的 payload/终态语义。

### 7.2 必须删除的旧实现

单一切换 PR 中删除：

- `health.rs` 旧多表状态与 `V3ProviderAdaptiveHistory` / score / EWMA / stage / correlation / rate-limit episode / policy streak；
- `health_chip.rs` 旧复杂芯片分支及旧 `health_plan` / `health_types` 中仅服务旧模型的类型；
- `health/manual.rs` 旧手动多表模型（改为单状态操作）；
- 旧 `health/persistence.rs` schema 与旧 probe schedule/backoff ladder；
- `global_cooldown.rs` 独立协调器及其持久化；
- `provider_cooldown_probe.rs` 旧 probe 状态；
- `provider_failure_runtime_policy` 中基于 `error.provider_error_action_policy` / `internal health_policy` 的续算路径，改为直接消耗统一表结果；
- `config` 中旧健康配置、内部 health policy 和 provider error disposition DSL（含校验与测试）；
- 旧架构文档/资源 map 中把 session cooldown、auth-key cooldown、provider probe、global cooldown、score 描述为独立健康 owner 的条目，同步更新为单状态/单表 owner 和新验证门禁。

### 7.3 不删除的边界

- 透明代理合同、SSE 终态/取消语义、provider 错误 witness/HTTP 透传、请求本地兼容性处理和 Error01-06 分类链；
- admin patrol/probe 诊断 API 本身（只读）；
- Target 的请求内候选排除、active-key 选择、priority/weight 调度和 sticky 机制；
- 路由策略、provider 请求兼容、协议投影和 payload/control 隔离。

## 8. 迁移与验证计划

1. 先落盘本设计文档并接入 `docs/README.md`；
2. 建立新单状态/单表模块、状态 key、持久化 schema v1 与纯表测试；
3. 迁移所有健康写入/读取/投影/手动 API 消费者；
4. 删除旧多表、旧 DSL、旧配置/内部策略和旧测试，同步资源/函数/调用边/验证 map；
5. 验证：
   - `cargo check --workspace --tests` 0 warning；
   - 单状态机/表穷举/父行-session 加严/指数退避/手动 Blocked/诊断只读/非 provider 不进表测试；
   - `npm run verify:v3-architecture-ci` 20/20；
   - `verify:fallback-hardcode`、`verify:agent-p0-payload-control-guard`、`verify:agent-contract-drift`；
   - `verify:v3-production-loc-budget` 与受影响公开入口黑盒；
6. 独立自查/Review、PR、必需 CI、合并 main，合并后按运行态变更执行 `npm run install:v3`、一次正式 `rccv3 restart`、4444 `/health`、真实 `/v1/chat/completions` 与 8777 patrol status 验证。

## 9. 已确认决策记录（无遗留假设）

- 单状态机 + 单存储；
- provider-key-model 为原子，状态表支持可选 session 键；
- 父行为硬约束，session 行只加严；
- 单一全量表，按归一化 `FailureKind` 分行，独立字段组合；
- 七类 `FailureKind`；
- `Healthy / Cooling / Probing / Blocked` 四态；
- `Cooling` 到期转 `Probing`，首个真实业务请求持有单次 trial；
- 表行定义指数退避；
- `Auth` / `QuotaBilling` 首次进入自动 `Blocked`，只持续到重启；
- 人工 `Blocked` 持久化；
- `Cooling` / 失败计数 / 退避等级持久化，重启时 `Probing` 退化为 `Cooling`；
- 用户配置只保留 `provider.health.enabled`；
- 首个真实业务请求可 reselect 一次，耗尽按透明代理边界投影；
- 非 provider 错误不进入处置表；
- 诊断 probe/patrol 只读；
- 单一切换 PR，无双轨/影子/feature flag；
- 新 schema 不迁移旧持久化健康状态。