# RouteCodex V3 算子化、语义分层、每层独立去耦与横竖向单出入口深度审计及解决方案总纲（2026-12-07）

- **审计基线**：`HEAD` == `origin/main` == `a4b9b37d8`（2026-12-07，`#734` / `#735` / `#736` 已合入后最新主线）
- **实测纯生产规模（剔除 `tests/`、`*_tests.rs` 及文件内 `#[cfg(test)]`）**：
  - 18 个 Workspace Crates 纯生产代码：**`160,419` 行**（另含文件内嵌 `#[cfg(test)]` `41,848` 行）
  - 核心集中度：`routecodex-v3-runtime` `75,390` 行（占比 `47.0%`）、`routecodex-v3-server` `20,988` 行（`13.1%`）、`routecodex-v3-provider-responses` `12,299` 行（`7.7%`）、`routecodex-v3-admin` `11,461` 行（`7.1%`）
- **审计四大铁律（验收标尺）**：
  1. **真算子化（True Operatorization）**：业务变换与生命周期节点均为无状态/显式上下文的强类型纯算子，零运行时全局锁槽位装箱，零算子旁路直调。
  2. **语义分层化（Semantic Layering）**：自顶向下严格划分为 `L0 Foundation/Types` ← `L1 Atomic Operators` ← `L2 Dialect Codecs` ← `L3 Unified Execution Skeleton` ← `L4 Server/Boundary Transport` ← `L5 Control/Observability Projection`，每层只承载单一抽象语义。
  3. **每层独立语义去耦合（Intra- & Inter-Layer Decoupling）**：严格单向 DAG 依赖（零跨层反向引用、零同层网状双向环、零 `include!` / `#[path]` 跨目录作用域污染、零 `pub use *` 全量符号泄漏）。
  4. **横竖向语义单出入口（Horizontal & Vertical Single Entry/Exit）**：
     - **横向（同层同一功能）**：全局唯一语义入口与唯一语义出口（如客户端 SSE 帧编码、尝试预算封口、错误源构造、失败终态投影、协议编排骨架各仅 1 个真源）。
     - **纵向（上下相邻层交界）**：上层进入下层仅经唯一门面入口（Facade Entry），下层返回上层仅经唯一契约出口（Typed Outcome Exit），严禁跳层直调底层构造器。

---

## 一、相对 `2026-12-06` 基线已合入进展核销（`#734`–`#736` 实测确认）

在 `#734`、`#735`（`f154a0adb`）与 `#736`（`a4b9b37d8`）合入后，以下 3 项历史问题已在 `HEAD` 消解，**禁止重复派单返工**：
1. **零消费者 `routecodex-v3-retention` crate 已物理消融**（`4f3445d14`）。
2. **`kernel.rs` 与 `provider_failure_runtime_policy.rs` 的 `include!` 已部分拆为原生子模块**（`169d7b513`、`fd01cf7de`），但 `provider_failure_runtime_policy.rs` 仍残留 6 处 `#[path = "..."]` 平铺文件引用。
3. **Gemini SSE `process_default()` 双预算自封口已摘除**（`f154a0adb`）：`gemini_relay_runtime.rs:639–651` 现仅产帧而不自建 builder 封口；**但遗留了「每帧仍跑 1 次 `ResponseStage::Frame.run` + 外层骨架再跑 1 次 = N+1 次单节点图调用」以及 Anthropic/Responses 两处 `process_default()` 未对称收口**。

---

## 二、四大审计维度全景评分与核心病灶总览

| 审计维度 | 当前评级 | 核心量化违例证据（全部基于 `a4b9b37d8` 纯生产代码实测） |
| :--- | :---: | :--- |
| **1. 算子化（Operatorization）** | **C-（半算子化 + 锁装箱仪式）** | ① `operation_runner/precompiled.rs:74–156,730–782` 用全局 `Mutex<HashMap<execution_id, Box<dyn Operator>>>`（`ScopedOperatorSlot`）+ `Arc<Mutex<Option<...>>>` 包装每一次单阶段调用；Gemini 流式 N 帧触发 **N+1 次** `ScopedOperatorSlot` 加锁建图运行；② **Err01 算子被严重旁路**：全仓 `build_v3_error_01_*` 裸构造在生产代码命中 **34 处**，而经 `run_v3_err01_source_raised_operator` 算子入口仅 **4 处调用点**。 |
| **2. 语义分层化（Semantic Layering）** | **D+（三核割裂 + 层次倒置）** | ① 同一“候选重试与流生命周期编排”分裂成 **3 套并列骨架**：`relay_runtime_core.rs`（`3,072` 行）、`responses_relay_runtime.rs`（`1,380` 行，0 次复用 `V3RelayProtocolCodec`）、`kernel/v3_direct_core.rs`（`2,031` 行）；② 下层 `nodes.rs:667–748` 反向 import `crate::hub_v1`（13 处）并越权做协议分发与 Error01 构造；③ `resp_chat_process_03_governed.rs`（`3,010` 生产行）混杂响应治理、refill 决策、refill 请求拼装、hook 注册 5 层语义。 |
| **3. 每层独立语义去耦（Decoupling）** | **D（10 组双向环 + 68 处物理穿孔）** | ① `routecodex-v3-runtime` 顶层 9 大语义域之间存在 **10 组双向循环依赖（Bidirectional Cycles）**（`kernel↔hub_v1`、`hub_v1↔operation_runner`、`hub_v1↔nodes`、`hub_v1↔shared_parts` 等）；② 全仓生产代码仍残留 **8 处 `include!`** 与 **60 处 `#[path = "..."]`** 跨目录强挂，外加 `lib.rs`（4 处 `*`）与 `hub_v1.rs`（**28 处 `pub use *`**）全量导出内部私有阶段符号。 |
| **4. 横竖向语义单出入口（Single Entry/Exit）** | **D+（入口爆炸 + 多头封口/多头写帧）** | ① **纵向入口膨胀**：Runtime + Server `executors.rs` 暴露 **41 个 `pub async fn execute_v3_*` 入口**，其中 **16 个生产零调用**、13 个仅内部互套；Server 跨层直引 `routecodex_v3_error` **176 次**（含 2 处直调 `build_v3_error_01_*` 绕过 Runtime）；② **横向出口分裂**：SSE `seal_after_validated_terminal` 仍有 **5 个生产封口点**（含 2 处违规 `process_default()`），SSE 帧字节/`[DONE]` 仍有 **6 处手写生产者**，失败 `status: 599` 与 `ProjectExternalHttp` 散落四协议各自重复实现。 |

---

## 三、逐项深度问题取证与根治解决方案（可直接拆票派发）

### 专题 A：算子化闭环与零锁强类型化（Operatorization）

#### 问题 A-1：`ScopedOperatorSlot` 全局互斥锁 + `Value` 伪装箱造成热路径锁竞争与双重包装
- **代码证据**：
  - `v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs:74–156`：每个算子节点持有一个进程全局单例 `ScopedOperatorSlot { operators: Mutex<HashMap<String, Box<dyn Operator>>> }`。
  - `precompiled.rs:730–805`：每次调用 `RequestStage::*.run` / `ResponseStage::*.run` / `ErrorStage::*.run` 时，都要执行：① 原子生成字符串 `execution_id` → ② 分配 `Arc<Mutex<Option<Result<T, E>>>>` 旁路槽 → ③ 锁住全局 `ScopedOperatorSlot.operators` 插入闭包 → ④ 构造 `HashMap` 调 `Runtime::new(...).run(&node.graph, ...)` → ⑤ 再次锁住全局 `ScopedOperatorSlot` 移除 `execution_id` → ⑥ 锁住 `result` 取出 `T`。
  - 在 `gemini_relay_runtime.rs:640` 流式路径下，**每一帧 SSE chunk** 都要走一遍上述全局 `Mutex<HashMap>` 插入与删除，高并发多流并跑时所有请求在同一把 `"frame_committed_client_response"` 节点 `Mutex` 上串行争抢！
- **根治解决方案（Sol-A1）**：
  1. **静态编译期校验与运行期零锁执行解耦**：`PreparedOperationRunner::compile()` 仅在启动初始化（`initialize()`）与契约测试中校验三张 DAG JSON 图的拓扑、边类型与 20 个标准算子签名登记；
  2. **无锁强类型算子执行器**：为 `RequestStage` / `ResponseStage` / `ErrorStage` 提供零全局 `Mutex`、零 `HashMap<String, Box<dyn Operator>>` 的强类型纯函数执行通道 `StageKernel::run_typed<In, Out, Err>(stage_id, ctx, f)`（`#[cfg(feature = "test-hooks")]` 下仅用 `AtomicU64` 递增阶段完成计数并追加 `&'static str` `trace`，生产热路径 **0 次堆分配、0 次 `Mutex::lock`**）；
  3. **Gemini 单帧回归纯编码工具**：`gemini_relay_runtime.rs:639` `project_v3_gemini_client_sse_frame` 改为直接调用 `FrameCommittedClientResponseJsonOperator::encode_sse_data(&client_response)`，确保单次 SSE 尝试中 `ResponseStage::Frame` 仅在 `relay_runtime_core.rs:63` 外层整次尝试提交时运行 **严格 1 次**（真正实现 `N+1 → 1`）。

#### 问题 A-2：Error 六阶段算子图入口不唯一（34 处裸 `build_v3_error_01_*` 旁路 `ErrorStage::Source`）
- **代码证据**：
  - 算子入口 `operation_runner/operators/err01_source_raised.rs:18`（`run_v3_err01_source_raised_operator`）全仓仅 4 个生产调用点（`provider_failure_runtime_policy.rs:240`、`gemini_relay_runtime.rs:848`、`openai_chat_relay_runtime.rs:608`、`kernel/direct_runtime_helpers.rs:213`）；
  - 其余生产路径全部绕过算子直接调用 `routecodex_v3_error::build_v3_error_01_*`：
    - `routecodex-v3-server/src/handlers/health_meta.rs:24`、`console/impl_bulk.rs:1144`（Server 跨层越权直调）；
    - `routecodex-v3-runtime/src/nodes.rs:667,690,704,714,748`（5 处）；
    - `routecodex-v3-runtime/src/operation_runner/{request_ingress.rs:40, resolve_target.rs:230, plan_execution.rs:594}`（3 处）；
    - `routecodex-v3-runtime/src/provider_failure_runtime_policy.rs:215,221,231,256,287`（5 处）；
    - `routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs:222,230,249`（3 处）。
- **根治解决方案（Sol-A2）**：
  1. 在 `operation_runner` 暴露唯一强类型错误源算子入口 `raise_v3_err01_source(kind, stage, code, message, input) -> V3Error01SourceRaised`（内部统一经 `ErrorStage::Source` 登记）；
  2. 将 Runtime 内上述 16 处裸调用全部收口至 `raise_v3_err01_source`；Server 内 2 处（`health_meta.rs:24`、`console/impl_bulk.rs:1144`）全部改走 `routecodex_v3_runtime::project_v3_server_boundary_error_via_sdk`；
  3. 在 `v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs` 增加调用点硬门禁：除 `routecodex-v3-error` 自身定义与 `operators/err01_source_raised.rs` 外，全仓生产代码禁止出现 `build_v3_error_01_`。

---

### 专题 B：语义分层化与三核编排合一（Semantic Layering）

#### 问题 B-1：同一“Attempt 选路/重试/流收集/失败收尾”层分裂为三套独立编排引擎
- **代码证据**：
  - **骨架 1（通用三协议 Relay）**：`hub_v1/skeleton/relay_runtime_core.rs`（`3,072` 生产行，`L187/1390/2595` 循环），承载 Gemini / Anthropic / OpenAI Chat；
  - **骨架 2（Responses 私有 Relay）**：`hub_v1/codecs/responses/responses_relay_runtime.rs`（`1,380` 生产行，`L268` 自建 `loop`）+ `responses_relay_failures.rs`（`1,196` 生产行），**0 次实现 `V3RelayProtocolCodec`**，自己独立维护一套候选切换、refill 循环与失败投影；
  - **骨架 3（Responses Direct 内核）**：`kernel/v3_direct_core.rs`（`2,031` 生产行，`L352` 自建 `loop`）+ `kernel/direct_runtime_helpers_stream.rs`（`1,235` 生产行）。
- **根治解决方案（Sol-B1）**：
  1. **第一阶段（Responses Relay 并轨）**：为 Responses 实现 `V3RelayProtocolCodec`，将 `responses_relay_runtime.rs:268` 的外层候选重试循环与 `responses_relay_failures.rs` 迁入 `execute_v3_relay_runtime_core`（refill 续写收敛为骨架级可选 `RefillContinuationPolicy` 扩展钩子），一次性砍掉 `responses_relay_failures.rs` 与重复编排约 `1,400+` 行；
  2. **第二阶段（Direct 与 Relay 编排层统一）**：将候选拉取、四层冷却复活轮转、尝试预算分配、首帧/空闲超时守护与 `V3RelayProviderFailurePolicyState` 推进下沉为统一的 **L3 `AttemptOrchestrator`**，Direct 仅作为“同构无损 Wire Codec + Direct Hook 绑定器”插入 `AttemptOrchestrator`（保留 `kernel.rs` 的 `execute_v3_responses_direct_runtime_kernel_core_resident` 门禁签名委托）。

#### 问题 B-2：`nodes.rs` 与 `resp_chat_process_03_governed.rs` 跨越多层语义职责
- **代码证据**：
  - `nodes.rs`（`759` 行）：既充当底层预算/提交流数据结构定义（被 `hub_v1` 引用 40 次），又在 `L656–755` 反向依赖 `crate::hub_v1::V3HubProviderWireProtocol` 做协议路由分发与 Error01 构造；
  - `hub_v1/resp_chat_process_03_governed.rs`（`3,010` 生产行）：把 ① L1 响应治理算子（ciphertext 剥离 / tool_markup 解析）、② L3 多轮 refill 续写决策（`L435–1120`）、③ L3 Hook 注册（`L1392`）全部塞进同一文件。
- **根治解决方案（Sol-B2）**：
  1. 将 `V3HubProviderWireProtocol`、`V3HubExecutionMode`、`V3AttemptBudget`、`V3CommittedClientSseBuilder` 下沉至零反向依赖的 **`L0 protocol_primitives`（或 `foundation`）**；把 `nodes.rs:656–755` 的协议决策上移至 `operation_runner/plan_execution.rs`，彻底切断 `nodes -> hub_v1`；
  2. 将 `resp_chat_process_03_governed.rs` 按职责一分为三：`operators/chat_process_resp/govern_response.rs`（纯 L1 响应算子，无治理需求时零拷贝短路透传）、`skeleton/refill_continuation.rs`（L3 续写状态机）、`hooks/chat_process_hooks.rs`（钩子绑定）。

---

### 专题 C：每层独立语义去耦（Intra- & Inter-Layer Decoupling）

#### 问题 C-1：`routecodex-v3-runtime` 内部存在 10 组双向依赖环（网状耦合）
- **代码证据（实测双向引用计数）**：
  1. `kernel` (`122`) ↔ `hub_v1` (`2`：`responses_relay_runtime.rs:410`、`responses_relay_types.rs:99` 引用 `crate::kernel::V3ResponsesRefillPrefix`)
  2. `kernel` (`51`) ↔ `hooks` (`2`：`hooks.rs:5,9`)
  3. `hub_v1` (`48`) ↔ `operation_runner` (`12`：`plan_execution.rs:2,216,256`)
  4. `hooks` (`40`) ↔ `hub_v1` (`3`：`anthropic_relay_runtime_helpers.rs:321`、`responses_relay_failures.rs:82,133`)
  5. `hub_v1` (`40`) ↔ `nodes` (`13`：`nodes.rs:168,186,225`)
  6. `hub_v1` (`36`) ↔ `provider_failure_runtime_policy` (`5`：`provider_failure_runtime_policy.rs:34,920,941`)
  7. `hub_v1` (`21`) ↔ `shared_parts` (`18`：`shared_parts/protocol_helpers.rs:3,119,144`)
  8. `operation_runner` (`11`) ↔ `provider_failure_runtime_policy` (`4`)
  9. `operation_runner` (`7`) ↔ `shared_parts` (`6`)
  10. `execution_control` (`3`) ↔ `shared_parts` (`2`)
- **根治解决方案（Sol-C1：确立严格五层单向 DAG）**：
  - 规定 `routecodex-v3-runtime` 内部唯一合法的依赖拓扑（只许上层引下层，同层平行域互不引用）：
    - **Layer 0 (`primitives`)**：`foundation`、`execution_control`、原语协议枚举与 `V3ResponsesRefillPrefix` 等纯值类型（**0 个 `crate::*` 向上引用**）；
    - **Layer 1 (`policy_and_operators`)**：`provider_failure_runtime_policy`（纯策略表与状态机）、原子算子实现、`token_estimation`、`tool_markup`（只引 Layer 0）；
    - **Layer 2 (`operation_runner`)**：阶段管线编排（只引 Layer 0 + Layer 1，删除对 `hub_v1` 的 12 处反向引用）；
    - **Layer 3 (`codecs`)**：四协议纯数据转换实现（只引 Layer 0..2，四协议平行隔离）；
    - **Layer 4 (`skeleton` & `hooks`)**：统一执行骨架（原 `relay_runtime_core` + `kernel`）与 Hook 装配（只引 Layer 0..3）。
  - 优先摘除代价极小的反向弱边（如 `hub_v1 -> kernel` 仅 2 处类型引用、`hooks -> kernel` 仅 2 处、`execution_control <-> shared_parts` 仅 2 处），再解除 `shared_parts` 大杂烩模块（按归属拆入 Layer 0 与 Layer 1），即可将 **10 个环一次性清零**，并写入 `verify-v3-module-boundaries.mjs` 静态禁环门禁。

#### 问题 C-2：68 处 `include!` / `#[path = "..."]` 跨目录寄生与 32 处 `pub use *` 破坏模块封装
- **代码证据**：
  - `#736` 仅清除了 `kernel.rs` 与 `provider_failure_runtime_policy.rs` 的 `include!`，全仓生产代码仍残留 **8 处 `include!`**（`config/types.rs:1449`、`config/validate.rs:823,1602`、`provider-responses/health.rs:2713,2714`、`provider-responses/wire.rs:1262`、`anthropic_relay_runtime.rs:972`、`openai_chat_relay_runtime.rs:1176,1498`、`request_outbound_format.rs:697`、`resp_chat_process_03_governed.rs:20`）与 **60 处 `#[path = "..."]`**（仅 `hub_v1.rs` 就用 `#[path]` 扁平强挂 40 个深层子文件，且 `provider_failure_runtime_policy.rs:1427–2651` 仍用 6 个 `#[path]` 挂载顶层散落文件）。
  - `hub_v1.rs` 含 **28 处 `pub use ...::*`**，`routecodex-v3-runtime/src/lib.rs` 含 **4 处 `pub use {hub_v1, nodes, provider_action_gate}::*`**，导致内部数百个私有辅助函数直接暴露为 crate 公开 API。
- **根治解决方案（Sol-C2）**：
  1. 为 `hub_v1/{codecs, operators, skeleton, sse_trees}` 及 `provider_failure_runtime_policy/` 建立标准目录树 `mod.rs`，将全部 8 处 `include!` 与 58 处非平台条件编译的 `#[path]`（仅保留 `active_key_control_storage.rs` 的 `unix.rs`/`windows.rs` 条件编译）替换为标准 Rust 子模块 + `pub(super)` / `pub(crate)` 显式可见性；
  2. 彻底清零 `lib.rs` 与 `hub_v1.rs` 中的 **32 处 `pub use *`**，改为显式窄门面导出列表。

---

### 专题 D：横竖向语义单出入口收口（Horizontal & Vertical Single Entry/Exit）

#### 问题 D-1【纵向跨层多入口】：Server → Runtime 存在 41 个 `execute_v3_*` 组合爆炸入口（16 个生产零调用）+ 废弃 `executors.rs` 双重分发
- **代码证据**：
  - 四协议 Relay 与 Direct 内核每增加一个参数（`transport` / `provider_health` / `client_headers` / `execution_mode` / `handoff` / `active_keys` / `initial_target`）就复制一个 `pub async fn execute_v3_*_with_*` 包装函数，全仓共 **41 个**，其中 **16 个在生产代码 `0` 调用**：
    - Anthropic 零调用 3 个：`anthropic_relay_runtime.rs:84,113,150`；
    - Gemini 零调用 1 个：`gemini_relay_runtime.rs:138`；
    - OpenAI Chat 零调用 1 个：`openai_chat_relay_runtime.rs:128`；
    - Responses Relay 零调用 2 个：`responses_relay_runtime.rs:206,450`；
    - Direct Kernel 零调用 5 个：`direct_kernel_entrypoints.rs:622`、`direct_protocol_plan.rs:541`、`v3_direct_core.rs:81,115,152`；
    - Server `executors.rs`（`1,142` 行）零调用 4 个：`executors.rs:38,51,58,85`（真实生产流量走 `handlers/non_responses.rs:106,237,367` 与 `endpoint_handlers.rs:466`，`executors.rs` 已沦为僵尸分发层，还反过来养活了 Runtime 里另外 6 个 `_with_default_transport*` 僵尸入口！）。
  - 此外，Server 层跨边界直接引用了 Runtime **41 个符号**、`routecodex_v3_error` **15 个符号（176 次引用）**。
- **根治解决方案（Sol-D1）**：
  1. **构建 Runtime 纵向唯一门面 `V3RuntimeIngressFacade`**：将所有可选横切依赖收敛进单一结构体 `V3RuntimeExecutionContext { transport, provider_health, active_keys, handoff, client_headers, execution_mode, initial_target }`，对外**仅暴露 2 个正式公开异步入口**（或按协议枚举分发的 **唯一入口 `execute_v3_proxy_request(protocol, manifest, request, ctx)`** + **唯一干跑入口 `execute_v3_proxy_dry_run(...)`**）；
  2. 删除或降级（`#[cfg(test)]` / `pub(crate)`）全部 **29 个**零调用及内部套娃兼容入口；消融 `routecodex-v3-server/src/executors.rs` 中的僵尸分发函数（将 `bin/v3-anthropic-relay-driver.rs:35` 改走统一门面）。

#### 问题 D-2【横向功能多出口 1】：客户端 SSE 尝试封口（5 处）与 `process_default()` 违规预算（2 处）未唯一化
- **代码证据**：
  - `#735` 修完 Gemini 后，全仓生产代码仍有 **5 个并列的 `seal_after_validated_terminal()` 封口 owner**：
    1. `hub_v1/skeleton/relay_runtime_core.rs:72`（Relay 外层真实 `attempt_budget` 封口 — **唯一合法 Relay owner**）
    2. `hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs:122`（Anthropic codec 内自封口，且 `:57` 公开函数仍绑死 `V3AttemptBudget::process_default()`）
    3. `hub_v1/codecs/responses/responses_relay_runtime.rs:1110`（Responses codec 内自封口，且 `:995` 公开函数仍绑死 `V3AttemptBudget::process_default()`）
    4. `kernel/direct_runtime_helpers_stream.rs:482`（Direct 流尝试封口）
    5. `kernel/direct_kernel_entrypoints.rs:618`（`rebuild_direct_committed_sse` 二次重建封口）
- **根治解决方案（Sol-D2）**：
  1. 对齐 `#735` Gemini 模式：Anthropic 与 Responses codec 只产出已编码语义帧序列，删除两处 `process_default()` 公开包装（测试调用显式传 `V3AttemptBudget::for_test()`），使 `hub_v1/` 生产路径 `process_default()` 彻底归零；
  2. 消除 `direct_kernel_entrypoints.rs:618` 的已封口流拆包二次重封（直接透传 `V3CommittedClientSseStream`），最终随 B-1 骨架统一收敛至全仓 **唯一** `AttemptSseCommitter::seal`。

#### 问题 D-3【横向功能多出口 2】：SSE 线帧字节与 `[DONE]` 哨兵存在 6 处手写生产者
- **代码证据**：
  - 标准出口：`hub_v1/server_resp_outbound_06_client_frame.rs:38`（`seal_done_sentinel` / `encode_sse_data` / `encode_sse_event`）；
  - 旁路手写点（5 处违规重复真源）：
    1. `hub_v1/codecs/responses/responses_relay_runtime.rs:972–975`：`build_v3_runtime_sse_json_frame` 手写 `format!("event: {event}\ndata: {data}\n\n")`（与 `FrameCommittedClientResponseJsonOperator::encode_sse_event` 完全重复！）；
    2. `routecodex-v3-server/src/executors.rs:69`：`frame.extend_from_slice(b"\n\ndata: [DONE]\n\n")`；
    3. `routecodex-v3-provider-responses/src/transport/websocket.rs:281`：`Bytes::from_static(b"data: [DONE]\n\n")`；
    4. `routecodex-v3-provider-responses/src/transport/websocket.rs:585`：`format!("event: {event_type}\ndata: {data}\n\n")`；
    5. `routecodex-v3-debug/src/flight_record_sanitize.rs:259`：硬编码 `"data: [DONE]"` 字面量拼接。
- **根治解决方案（Sol-D3）**：
  1. 将无协议耦合的纯 RFC 8895 SSE 帧字节编码原语（`DONE_SENTINEL_BYTES`、`encode_sse_data_frame`、`encode_sse_named_event_frame`）下沉至最底层 `routecodex-v3-sse` crate 作为**全仓唯一字节布局真源**；
  2. `server_resp_outbound_06_client_frame.rs`、`responses_relay_runtime.rs:972`、`provider-responses/transport/websocket.rs:281,585`、`debug/flight_record_sanitize.rs:259` 全部调用 `routecodex-v3-sse` 原语，删除 `executors.rs:69` 死代码。

#### 问题 D-4【横向功能多出口 3】：四协议失败收尾（`status: 599` / `ProjectExternalHttp`）与 SSE 解码树双重实现
- **代码证据**：
  - 四协议各自维护一份几乎同构的 `provider_failure_output` / `assemble_failure_output`（`gemini_relay_runtime.rs:1058`、`anthropic_relay_runtime_helpers.rs:409`、`openai_chat_relay_failure_output.rs:3`、`responses_relay_failures.rs:681`），`599` 状态字面量散落 38 处，`V3ProviderTerminalDisposition::ProjectExternalHttp` 判定散落 6 处；
  - `hub_v1/sse_trees/` 中 `openai_chat_sse_tree.rs`（`1,453` 生产行）39 个导出项中有 **38 个零生产消费者**；同时 `SseStreamTransducer` 与 `sse_object_pipeline::SseObjectFrame` 在 Responses / OpenAI Chat 内形成两套重叠的帧→对象状态机。
- **根治解决方案（Sol-D4）**：
  1. 在 `relay_runtime_shared`（或 `AttemptOrchestrator`）提炼唯一失败输出组装算子 `project_v3_terminal_relay_failure(policy_outcome, protocol_error_wire_formatter)`，把 `599` 内部断流与 `ProjectExternalHttp(witness)` 判定收口为 **1 处**，四协议仅提供 `< 30` 行的错误 JSON 壳格式化函数；
  2. 物理消融 `openai_chat_sse_tree.rs` 中 38 个零消费者死导出及 `responses_sse_tree_projection.rs` 空转重导出，统一流式帧解码到单一 `SseStreamTransducer` 入口。

#### 问题 D-5【纵向控制面多出口】：路由与健康实时拓扑跨 4 个模块各自拼装导出
- **代码证据**：
  - `routecodex-v3-runtime/src/diagnostics.rs`（`609` 行）、`routecodex-v3-server/src/live_snapshot.rs`（`1,685` 行）、`routecodex-v3-server/src/console/impl_bulk.rs`（`1,828` 行）、`routecodex-v3-admin/src/api/{routes.rs, deploy.rs}`（`2,548` 行）四处各自读取路由池与健康状态拼装视图，缺乏纵向唯一只读投影出口。
- **根治解决方案（Sol-D5）**：
  - 在 Runtime `diagnostics` 定义唯一权威只读拓扑投影出口 `project_v3_routing_topology_snapshot(manifest, health_reader, active_keys) -> V3RoutingTopologySnapshot`，Server `live_snapshot`、CLI Console 与 Admin `/api/routes` 仅做薄序列化转发，禁止二次计算选路/冷却语义。

---

## 四、实施批次编排与可机检门禁（供 HumanAgent `routecodex` 负责人直接派单验收）

按**写域互斥、先断环收口再并轨消融**原则，划分为 5 个独立可并行/接力批次：

| 批次 | 标题 | 覆盖问题 | 核心写域 | 可机检硬验收断言（Gate Assertions） |
| :--- | :--- | :--- | :--- | :--- |
| **Batch 1** | **算子去全局锁 & Error01/SSE 帧字节唯一真源收口** | `A-1`, `A-2`, `D-3` | `operation_runner/precompiled.rs`, `err01_source_raised.rs`, `routecodex-v3-sse`, `server/src/{handlers/health_meta.rs, console/impl_bulk.rs}`, `provider-responses/src/transport/websocket.rs` | ① `precompiled.rs` 热路径零 `Mutex<HashMap<String, Box<dyn Operator>>>`；② Gemini 流式单次尝试 `ResponseStage::Frame` 执行次数 == `1`；③ 生产路径 `build_v3_error_01_` 仅存在于 `routecodex-v3-error` 与 `err01_source_raised.rs`；④ 生产路径 `"data: [DONE]"` 仅存在于 `routecodex-v3-sse` |
| **Batch 2** | **SSE 尝试封口唯一化 & `process_default()` 清零 & `sse_trees` 死代码消融** | `D-2`, `D-4`(SSE部分) | `codecs/{anthropic, responses}`, `kernel/direct_kernel_entrypoints.rs`, `hub_v1/sse_trees/*` | ① `grep -rn "process_default()" v3/crates/routecodex-v3-runtime/src/hub_v1` 生产命中 == `0`；② `openai_chat_sse_tree.rs` 零消费者导出清零（文件减重 `> 1,100` 行） |
| **Batch 3** | **纵向唯一入口门面（砍 29 个冗余入口 + 退役 `executors.rs`）& 物理模块去 `include!`/`#[path]`/`pub use *`** | `C-2`, `D-1` | `hub_v1.rs`, `lib.rs`, `server/src/executors.rs`, `config/src/{types,validate}.rs`, `provider-responses/src/health.rs` | ① 每协议/内核公开执行入口 `<= 1`（或统一 `V3RuntimeIngressFacade`），`executors.rs` 4 个零调用入口删除；② `hub_v1.rs` 与 `lib.rs` 中 `pub use *` == `0`；③ 非平台条件编译的 `include!` / `#[path]` == `0` |
| **Batch 4** | **五层单向语义分层去耦（清零 10 组双向依赖环 + 拆分 `nodes.rs` 与 `resp_chat_process_03`）** | `B-2`, `C-1` | `foundation.rs`, `nodes.rs`, `shared_parts/*`, `resp_chat_process_03_governed.rs`, `verify-v3-module-boundaries.mjs` | ① Runtime 9 大顶层域之间双向依赖环数量 == `0`（由 `verify-v3-module-boundaries.mjs` 机检锁定）；② `resp_chat_process_03_governed.rs` 拆分为纯 L1 响应算子（`< 1,200` 行）与 L3 refill 模块 |
| **Batch 5** | **Responses Relay 并入通用骨架 + 失败收尾唯一算子 + 路由拓扑唯一投影出口** | `B-1`, `D-4`(失败部分), `D-5` | `codecs/responses/responses_relay_runtime*.rs`, `responses_relay_failures.rs`, `skeleton/relay_runtime_{core,shared}.rs`, `diagnostics.rs`, `live_snapshot.rs` | ① Responses Relay 正式实现 `V3RelayProtocolCodec` 并接入 `execute_v3_relay_runtime_core`，删除 `responses_relay_failures.rs` 重复投影；② `ProjectExternalHttp` 与 `599` 失败组装收口至唯一算子；③ 全量 `cargo test --workspace` 与架构门禁 100% 全绿 |
