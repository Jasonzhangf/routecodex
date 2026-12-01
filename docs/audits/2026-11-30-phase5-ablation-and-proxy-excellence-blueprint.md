# RouteCodex V3 Phase 5 深度消融与透明代理卓越架构执行蓝图

- **权威基线提交**：`origin/main` @ `57aa0796cb`（已完成 P2–P4 合并，含 `#667`–`#680`）
- **基线实测规模**：
  - `v3/crates`（18 个 Workspace Crates）纯生产代码（剔除 `tests/` 与文件内 `#[cfg(test)]`）：**`159,956` 行**
  - `v3/crates` 生产源文件内嵌 `#[cfg(test)]` 模块：**`41,399` 行**（合计 `201,355` 行）
  - `v3/admin-webui` 非测试前端源码：**`11,136` 行**
- **Phase 5 总目标**：围绕**“共享骨架配置化、热路径零冗余校验/SHA/克隆、声明式兼容与 400 自愈 + 按需黑匣子 Debug、确定性资源回收与全景路由呈现”**四大主轴，净消融 **`27,500 ~ 38,500` 行**纯生产代码（削减约 `17% ~ 24%`），将 RouteCodex V3 打磨为极低首字节延迟（TTFT）、未知扩展默认无损透传、故障自动降级自愈的高可用透明代理。
- **执行定位**：本文档为唯一权威设计真源。执行 Agent（Antigravity）须严格在基于 `origin/main` 新建的独立 Git Worktree / 分支中按里程碑推进红绿测试、代码消融与门禁验证，**严禁自行篡改既定选路与错误终态业务合同**。

---

## 一、全局红线、业务不变量与架构门禁约束（必读）

1. **宿主机运行实例零干扰红线**：
   - 严禁执行 `rcc stop`、`rcc start`、`rcc restart`、`pkill`、`killall` 或读写宿主机 `~/.rcc/` 生产状态目录。
   - 所有单元与黑盒集成测试必须绑定 `127.0.0.1:0` 临时端口与 `TempDir`。
2. **权威四层选路、冷却复活与终态返回合同（严禁退化）**：
   - **Tier 1（命中分类池）**：按池内 `priority` tier 从高到低依次选路；健康候选间切换 **`0ms` 立即切换**。
   - **Tier 2（降级 `default` 池）**：非 `default` 分类池健康候选耗尽后，自动降级至 `default` 池。
   - **Tier 3（冷却池复活序轮转）**：当分类池与 `default` 池均无健康候选时，绝不报错断流；对仅因自动健康冷却受阻（不含手动禁用或时间窗口外）且本请求内累计失败 `< 3` 的候选，严格按 **`(attempt_count ASC, cooldown_until_ms ASC, tier_rank DESC, effective_priority DESC)`** 依次轮转尝试。
   - **通了即刻复活**：冷却候选只要在真实业务请求中打通（完整业务成功），无论原 `cooldown_until_ms` 是否到期，立即原子清零冷却计时、连续失败计数并广播可用态恢复。
   - **递增退避封顶 `30s` + 全员满 3 次终态返回**：冷却轮转或多轮重试切换前执行可被客户端断连取消的退避等待（阶梯 `[1_000, 2_000, 5_000, 10_000, 20_000, 30_000]` ms，单次严格封顶 `30_000ms`）；仅当所有合规候选均不可用且**每个候选在本请求内累计失败均满 `3` 次**后，才向客户端投影终态错误。
3. **26 项声明式架构门禁与边界铁律（`v3/scripts/architecture/declarative-gates.json` & `verify-v3-module-boundaries.mjs`）**：
   - `v3-client-sse-head-commit`：`v3/crates/routecodex-v3-server/src/client_sse_transport.rs` 严禁引入 `routecodex_v3_runtime`、`routecodex_v3_provider`、`serde_json`、`regex`。
   - `v3-kernel-direct-hook-binding`：`v3/crates/routecodex-v3-runtime/src/kernel.rs` 必须保留 `execute_v3_responses_direct_runtime_kernel_core_resident` 与 `crate::hooks::responses_direct_prepare_before_send` 绑定入口（内部委托至统一执行骨架）。
   - `v3-crate-isolation-*`：`routecodex-v3-server/src/lib.rs`、`routecodex-v3-cli`、`routecodex-v3-virtual-router` 严禁直接依赖 `routecodex_v3_provider_responses`。
   - `v3-error-identity-policy-pure`：`identity_policy.rs` 保持零 I/O 纯函数算子（无 `tokio`/`reqwest`/`std::fs`）。
   - `verify-v3-operation-runner-dagpipe.mjs`：保留 `docs/architecture/dagpipe/v3.operation_runner.request.graph.json` 与 `docs/architecture/manifests/v3.operation_runner.field_profiles.v1.yml` 的声明式契约完整性。
   - `webui-providers-submodules-under-budget`：`v3/admin-webui/app/views/providers/*.js` 单文件严格 `< 560` 行；HTML 零内联 `<style>`、零外部 CDN。
   - `v3/Cargo.toml` 严禁全局 `dead_code = "allow"`，每次提交必须零编译警告。

---

## 二、分维度深度消融与升级技术方案

### WS-1（维度 1）：骨架化、配置化、共享骨架，消除重复基建
**目标净消融：`11,000 ~ 15,000` 行纯生产代码（并将超 500 行的内联 `#[cfg(test)]` 抽离至独立 `tests.rs`）**

#### 1.1 合并 Direct 内核与四大协议 Relay 运行时为单一 `V3UnifiedAttemptSkeleton`
- **现状痛点**：
  - Direct 簇（`kernel.rs` `1,766` 行、`kernel/v3_direct_core.rs` `1,801` 行、`kernel/direct_runtime_helpers.rs`、`kernel/direct_runtime_helpers_stream.rs` `1,186` 生产行）与 Relay 簇（`hub_v1/skeleton/relay_runtime_core.rs` `2,810` 行、`relay_runtime_shared.rs` `1,848` 行，外加 `responses_relay_runtime.rs` `1,368` 行 + `responses_relay_runtime_inner.rs` `1,643` 行、`openai_chat_relay_runtime.rs` `1,616` 行、`gemini_relay_runtime.rs` `1,206` 行、`anthropic_relay_runtime*.rs` `1,992` 行）仍在并行维护候选迭代、首帧/空闲超时守护、流状态结算与错误切换循环。
- **改造动作**：
  1. 在 `v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/` 下提炼唯一泛型执行骨架 `V3UnifiedAttemptSkeleton<D: V3WireDialect>`，统一接管：
     - 四层候选拉取、冷却复活轮转与 `[1s..30s]` 可取消退避等待；
     - Transport 发送超时、SSE 首帧超时（`guard_relay_sse_first_frame_with_elapsed`）与空闲超时（`guard_v3_provider_sse_idle`）；
     - `V3ProviderHealthStore` 成功即刻复活结算与失败计数推进；
     - 客户端断连取消联动与 Flight Recorder 诊断事件采集。
  2. 定义精简无状态协议接口 `trait V3WireDialect`（仅含 `peek_inbound_route_meta`、`encode_provider_request`、`decode_provider_response`、`transduce_sse_frame`、`project_client_error`）。
  3. **Direct 退化为 `PassthroughWireDialect`**：`kernel.rs::execute_v3_responses_direct_runtime_kernel_core_resident` 保留签名与 `responses_direct_prepare_before_send` 钩子调用以满足 `v3-kernel-direct-hook-binding`，内部直接委托 `V3UnifiedAttemptSkeleton<ResponsesPassthroughDialect>`，裁撤 `v3_direct_core.rs`、`direct_runtime_helpers.rs`、`direct_runtime_helpers_stream.rs` 中与 `relay_runtime_core.rs` 重复的循环与流收集代码。
  4. **四协议 Relay 瘦身为纯协议适配器**：消融 `responses_relay_runtime_inner.rs`、`openai_chat_relay_runtime.rs`、`gemini_relay_runtime.rs`、`anthropic_relay_runtime_helpers.rs` 中各自复制的重试/健康句柄包装（如 `V3ResponsesRelayProviderHealthHandle` 等重复胶水）。

#### 1.2 五套 SSE 解析树收敛为“同构 `Bytes` 直通 + 单一配置化转译器”
- **现状痛点**：
  - `hub_v1/sse_trees/provider_sse_json_codec.rs`（`1,055` 生产行 + `1,386` 内联测试行）、`responses_sse_tree.rs`（`1,677` 行）、`openai_chat_sse_tree.rs`（`1,453` 行）、`anthropic_sse_tree.rs`（`909` 行）、`direct_runtime_helpers_stream.rs`（`L685–777` `split_direct_sse_segments`）与 `routecodex-v3-sse/src/lib.rs`（`871` 行）各自重复实现 SSE 帧切分、JSON 解析、`tool_calls` 增量聚合和 `usage` 提取。
- **改造动作**：
  1. 唯一底层帧切分器下沉至 `routecodex-v3-sse`，基于 `Bytes` 切片提供零分配事件帧迭代（删除 `direct_runtime_helpers_stream.rs` 中手写的 `split_direct_sse_segments` / `direct_sse_segment_end`）。
  2. **同构快速通道（Same-Wire Fast-Path）**：当入站协议与出站上游协议一致且当前 `(provider, model)` 未开启 `tool_markup` 流式重写时，SSE 数据帧直接原样 `Bytes` 转发下游，仅对终止帧（`response.completed` / `message_delta` / `[DONE]` 前最后一帧）做轻量 `usage` 嗅探，彻底消除中间逐帧 `serde_json::from_slice -> to_vec` 往返开销。
  3. **异构转换统一状态机**：跨协议流转换收敛为单一 `SseStreamTransducer` + 各协议增量事件表，消融四棵 SSE 树中重复的状态追踪与 keepalive 过滤样板。

#### 1.3 消融进程内 24 处 `Value -> Value` 动态算子序列化仪式与手写出站搬运
- **现状痛点**：
  - `routecodex-v3-runtime` 内存在 **24 个 `fn execute(&self, input: Value, _: &OperatorContext) -> Result<Value, String>`** 包装器（包括 `operation_runner/operators/err01_source_raised.rs:141` 至 `err06_client_projected.rs:38` 等 6 个直接丢弃 `_input` 的空壳算子，以及 `plan_execution.rs:400`、`req_inbound_02_normalized.rs:145`、`resp_chat_process_03_governed.rs:1519`、`provider_req_compat_06_provider_compat.rs:73` 等），在进程内强类型阶段之间制造无意义的 `Value` 转换仪式。
  - `request_outbound_format.rs`（`1,739` 行）与 `request_outbound_gemini.rs`（`1,444` 行）仍保留大量手写字段逐一搬运代码。
- **改造动作**：
  1. 在保留 `v3.operation_runner.request.graph.json` 与 `field_profiles.v1.yml` 声明式契约通过 `verify-v3-operation-runner-dagpipe.mjs` 的前提下，**运行时主链路一律直接调用强类型 Rust 函数 / 原地 `&mut Value` `field_walker`**，消融 `nodes.rs`（`2,051` 行）与 `operation_runner` 中的动态 `Value` 装箱拆箱包装器与未被引用的冗余构造器。
  2. 将 `request_outbound_format.rs` 与 `request_outbound_gemini.rs` 的同义字段映射全面迁入 `field_walker` 声明式 profile 表，净砍一半以上手写投影分支。
  3. 同步更新 `docs/architecture/v3-runtime-module-registry.yml`、`v3-function-map.yml` 与 `v3-mainline-call-map.yml`。

---

### WS-2（维度 2）：消融不必要验证、校验、SHA 与重分词克隆，最大化透明代理效率与可用性
**目标净消融：`5,500 ~ 7,500` 行纯生产代码，显著降低大上下文请求 TTFT 与 CPU 占用**

#### 2.1 消融热路径 `tiktoken-rs` 全量分词与整包 `body.clone()`
- **实证锚点**：
  - `v3/crates/routecodex-v3-runtime/src/token_estimation.rs`（`739` 行）：`estimate_v3_request_tokens`（`L16`）与 `estimate_v3_current_turn_tokens`（`L40`，其中 `L41: let mut current_turn = body.clone();` 直接深拷贝整棵数 MB 请求 JSON 树！）在每次请求选路前（`nodes.rs:449,707`、`responses_relay_runtime.rs:912`）同步调用 `tiktoken_rs` BPE 分词器遍历全部历史消息。
- **改造动作**：
  1. 用零克隆、零分配的字节级单遍扫描估算器替代 `tiktoken_rs`：直接借用遍历 `&Value`（对 `current_turn` 仅切片引用 `&messages[start..]` / `&input[start..]`，**严禁 `body.clone()`**），按 `ascii_bytes / 4 + non_ascii_bytes / 2` 极速估算路由阈值所需 token 量级（路由分类仅用于 `longcontext` 阈值分流，无需精确 BPE 词表；真实计费以响应上游返回的 `usage` 为准）。
  2. 从 `v3/Cargo.toml` 与 `v3/crates/routecodex-v3-runtime/Cargo.toml` 中彻底移除 `tiktoken-rs` 依赖（减小二进制体积数 MB 并提速编译与热路径）。

#### 2.2 瘦身全仓最大单文件 `resp_chat_process_03_governed.rs`（`3,073` 生产行）与 `req_inbound_02_normalized.rs`（`1,069` 行）
- **实证锚点**：
  - `resp_chat_process_03_governed.rs:32–70`：`json_object_has_duplicate_keys_at_resp03` 通过自定义 `DuplicateKeyVisitor` 对响应原始 JSON 字符串做二次反序列化扫描。
  - `req_inbound_02_normalized.rs:288–475`：`merge_responses_chat_histories` / `responses_merged_chat_canonical` 对输入载荷做深度递归归一化克隆。
- **改造动作**：
  1. **确立 Open-World 透明转发铁律**：入口绝不因为不认识上游新模型的新增字段（如新型 `reasoning` 参数、新 tool 类型、自定义扩展属性）而报本地 `400` 或按白名单剥离字段；仅校验协议最底线结构（如 JSON 合法性及路由所需 `model`）。
  2. 在 `req_inbound_02_normalized.rs` 增加零拷贝短路：当请求仅包含单一历史源（仅 `input` 或仅 `messages`）且无双源冲突时，直接原位传递，跳过 `merge_responses_chat_histories` 递归重建。
  3. 在 `resp_chat_process_03_governed.rs` 移除常态执行的 `DuplicateKeyVisitor` 二次解析与冗余 tool-thinking 递归巡检：仅当上下文明确启用了自定义 tool wrapper / thinking 剥离策略时才按需执行原地修补，否则直接零拷贝透传响应体。

#### 2.3 全仓 `Sha256` 热路径消融账本
- **实证锚点与精确处置**：
  1. **热路径彻底清退（零 `sha2`）**：
     - `v3/crates/provider-compat-core/src/lib.rs:1415`（兼容层 ID 生成）
     - `v3/crates/provider-compat-core/src/custom_tool_function.rs:518`（自定义工具调用哈希）
     - `v3/crates/provider-compat-core/src/namespace_tools.rs:15`（命名空间工具名映射摘要）
     - **动作**：全部替换为确定性 64-bit FNV-1a 纯整数快速格式化（`<20` 行无依赖常量函数），从 `provider-compat-core/Cargo.toml` 移除 `sha2` 依赖。
  2. **配置发布期预计算缓存（移出运行期重复计算）**：
     - `v3/crates/routecodex-v3-provider-responses/src/health/persistence.rs:578,587,593,603,611`（`update_listener_identity_digest` / `update_provider_scope_digest` 遍历整份 `V3Config05ManifestPublished` 计算 `Sha256`）。
     - **动作**：在 `V3Config05ManifestPublished` 构建发布时一次性计算 `scope_fingerprint: String` 缓存于结构体字段，运行期健康持久化直接读取字符串引用，零重复哈希。
  3. **仅冷路径保留**：配置文件与部署产物完整性校验（`routecodex-v3-config/src/store.rs:132`、`provider_config.rs:93`、`routecodex-v3-config-mgmt`、`routecodex-v3-admin/src/api/deploy.rs:280,297`）不在请求热路径，予以保留。

#### 2.4 精简配置静态审讯与串行动作门禁
- **实证锚点**：
  - `routecodex-v3-config/src/validate.rs`（`1,692` 生产行）：`L545–595` `closed_list` 硬编码封闭枚举拦截、`L774–805` `is_gpt_series_model_id` 按模型名前缀硬编码猜测能力。
  - `routecodex-v3-runtime/src/provider_action_gate.rs`（`1,042` 行）与 `execution_control.rs`（`1,065` 生产行）。
- **改造动作**：
  1. 精简 `validate.rs`：只保留端口冲突、路由池引用完整性、鉴权必填项校验；移除对模型 ID 命名猜测的能力硬编码注入，保持配置扩展字段原样透传。
  2. 收敛 `provider_action_gate.rs` 与 `execution_control.rs`：确保正常跨会话健康请求绝不经过任何全局串行锁排队，热路径仅做原子 `in_flight` 租约计数与单请求四层退避控制。

---

### WS-3（维度 3）：声明式兼容性设计、错误收集与 400/422 自动修复能力、按需黑匣子 Debug
**目标净消融：`6,000 ~ 8,500` 行纯生产代码，补齐线上自动兼容自愈闭环**

#### 3.1 四处分裂的 Compat 逻辑收敛为声明式双向管道
- **现状痛点**：厂商兼容逻辑散落在 `provider-compat-core`（`5,875` 总行）、`hub_v1/provider_req_compat_06_provider_compat.rs`（`1,905` 行）、`tool_markup/`（`2,154` 行）与 `gemini_request_normalization.rs`（`1,092` 行）。
- **改造动作**：
  1. 在 `provider-compat-core` 定义统一的声明式 `CompatProfileSpec`（支持静态 TOML/表配置 + 运行时动态叠加）：
     - `unsupported_request_paths: &[&str]`（原地剥离不支持参数）
     - `field_renames: &[(&str, &str)]`
     - `empty_tools_policy: Keep | StripEmpty`
     - `system_role_policy: Keep | MergeIntoFirstUser | DeveloperRole`
     - `tool_transport: Native | XmlMarkupFallback`
  2. 将 `provider_req_compat_06_provider_compat.rs` 瘦身为调用 `provider-compat-core` 的薄胶水层（`< 250` 行），严格执行**“只修改声明冲突字段，其余未知字段 100% 无损保留”**，且所有请求端降级变换（如 `namespace_tools`、`tool_markup`）通过每请求携带的轻量 `CompatRestorePlan` 在响应/SSE 侧成对还原。

#### 3.2 压缩 `6,818` 行错误策略代码 + 落地“400/422 未知参数自动剥离自愈”与“401 令牌热刷重放”
- **现状痛点**：`provider_failure_runtime_policy.rs`（`2,573` 生产行）、`routecodex-v3-error/src/lib.rs`（`1,638` 生产行）、`responses_relay_failures.rs`（`1,536` 行）、`provider_failure_runtime_policy_health.rs`（`1,022` 行）存在 Direct/Relay 双轨错误映射冗余，且遇到上游 `400` 不支持参数时只能盲切或失败。
- **改造动作**：
  1. **消融双轨错误投影**：合并 `responses_relay_failures.rs` 与 `provider_failure_runtime_policy*.rs` 中的重复分类与 witness 构造逻辑，严格以配置策略表为唯一分类真源。
  2. **新增上游 `400/422` 参数级自动剥离自愈（`LearnedCompatDenylist`）**：
     - 当上游返回 `400` 或 `422`，且错误响应体命中明确的不支持参数模式（如 `Unknown parameter: 'reasoning_effort'`、`Unrecognized request argument supplied: store`、`parallel_tool_calls is not supported`、`Extra inputs are not permitted: metadata / stream_options / service_tier`）：
     - 提取被拒顶层/嵌套可选字段名（严禁剥离 `model`、`messages`、`input`、`tools` 核心语义载荷）；
     - 写入有界内存表 `LearnedCompatDenylist`（键为 `(provider_id, model_id)`，容量上限 `1024` 项，带过期时间与命中计数）；
     - **在当前尝试内原地剥离该字段并立即重发 1 次（不计入该候选的 `3` 次健康失败配额，也不拉黑节点健康度！）**，后续命中同一 `(provider_id, model_id)` 的请求自动前置剥离该字段，真正实现新网关/旧模型零人工介入自适应兼容。
  3. **OAuth `401` 单航次静默刷新重放**：当 OAuth 类型目标返回 `401 Unauthorized` 时，通知 `routecodex-v3-oauth/src/resolver.rs` 失效当前缓存并单航次（Single-Flight）刷新令牌后原地重放 1 次，仅刷新后仍失败才转入常规错误切换。

#### 3.3 收敛三套观测存储为“2xx 零克隆 + 异常全息黑匣子（Flight Recorder）”
- **现状痛点**：调试与观测横跨 `routecodex-v3-debug/src/observability_store.rs`（`2,434` 生产行）+ `sample_store.rs`（`880` 生产行）、`routecodex-v3-server/src/webui_observability/persistence.rs`（`1,117` 行）与 `runtime/src/diagnostics.rs`（`591` 生产行）。
- **改造动作**：
  1. **正常 `2xx` 热路径零重度快照**：正常业务请求绝不克隆 JSON `Value`、绝不写样本文件，仅通过无锁/轻量异步通道投递结构化指标摘要（耗时、选路跳数、命中池、`usage`、状态码）。
  2. **异常与按需全息捕获（Flight Recorder）**：当且仅当请求发生 **非 `2xx` 错误、SSE 非正常终态断流、触发 `400` 参数自动剥离自愈、或携带请求头 `x-routecodex-debug: 1`** 时，零拷贝复用请求生命周期已持有的 `Arc<Bytes>` 入站原始体，连同 `Vec<AttemptTraceRecord>`、Compat 修补摘要、实际出站帧头/体与上游原始错误帧异步写入 `sample_store`（自动脱敏 `Authorization` / `x-api-key` / Cookie）。
  3. 提供统一 Admin API `/api/debug/flight-records/:request_id` 与一键导出脱敏复现包（可直接回放的 `curl` 脚本或最小化回归 JSON 夹具）。

---

### WS-4（维度 4）：确定性资源回收管理与四层路由全景呈现
**目标净消融：`5,000 ~ 7,500` 行纯生产代码，根治资源驻留泄漏并统一路由可视化真源**

#### 4.1 全生命周期确定性资源回收与 Lifecycle/Hooks 基建瘦身
1. **消除残留按次新建 HTTP Client**：
   - 修复 `v3/crates/routecodex-v3-provider-responses/src/transport.rs:2107`（模型发现每次调用 `reqwest::Client::builder().build()` 新建连接池与 TLS 上下文），统一复用共享 `reqwest::Client` 并通过 `request.timeout(remaining)` 设置单请求超时。
2. **下游断连 `0ms` 联动取消上游流与退避睡眠**：
   - 在严格遵守 `v3-client-sse-head-commit` 门禁（`client_sse_transport.rs` 不引入 runtime/provider/serde_json/regex）的前提下，在 `client_sse_transport.rs`（`L59` `V3ClientDisconnectSlot`）绑定轻量 `tokio::sync::watch::Sender<bool>` 断连信号（客户端响应流 `Drop` 时立即置 `true`）；
   - 上游 SSE 读取循环、非流式等待以及四层选路的 `[1s..30s]` 退避 `sleep` 全部通过 `tokio::select!` 监听该信号，实现客户端关闭瞬间 `0ms` 中止上游连接并通过 RAII `Drop` 守卫立即归还 `in_flight` 计数。
   - `v3/crates/routecodex-v3-server/src/websocket.rs` 双向转发任务统一纳入 `JoinSet` / `AbortHandle` 配对守卫，任一侧退出立即 abort 对向协程。
3. **内存表与磁盘样本有界化（Bounded Retention）**：
   - 提取通用 `BoundedTtlMap<K, V>`（固定 `max_entries` + 写入时摊销清理过期项），统一约束 `health.rs` 动态会话冷却表、`oauth/resolver.rs` 令牌状态表与 `LearnedCompatDenylist`。
   - 提取单一 `DiskRingQuota { max_files, max_total_bytes, max_age }` 工具，统一收敛 `sample_store.rs`、`webui_observability/persistence.rs` 与 `config-mgmt` 备份目录裁剪逻辑。
4. **消融 `hooks` / `lifecycle` 重复造轮子与过度进程编排**：
   - 删除 `v3/crates/routecodex-v3-hooks/src/lib.rs:69–230` 手写的 160 行公历闰年/日期解析算法（`days_in_month`、`days_from_civil`、`civil_from_days`、`parse_iso8601_to_epoch_nanos`），直接复用 Workspace 已有的 `chrono` crate。
   - 精简 `routecodex-v3-lifecycle`（`lib.rs` `2,362` 行、`hooks_sidecar.rs` `1,648` 行、`control_plane.rs` `1,283` 行）与 `restart_handoff.rs`（`1,389` 行）中冗余的状态回执包装与孤儿清理胶水，子进程统一强制 `kill_on_drop(true)` + 文件锁 `flock` 生命周期绑定。

#### 4.2 四处路由组装归一为单一 `V3RoutingTopologyProjection` + WebUI 全景呈现
1. **后端单一投影真源（消除四处重复拼装）**：
   - 当前 `routecodex-v3-runtime/src/diagnostics.rs`（`591` 生产行）、`routecodex-v3-server/src/live_snapshot.rs`（`1,685` 行）、`routecodex-v3-server/src/console/impl_bulk.rs`（`1,828` 生产行）与 `routecodex-v3-admin/src/api/routes.rs`（`1,194` 行）+ `deploy.rs`（`1,983` 生产行）各自重复组装路由池、目标健康度与统计视图。
   - 收敛为唯一权威投影结构 `V3RoutingTopologyProjection`，一次性输出，CLI 状态输出、Live Snapshot 与 Admin `/api/routes` 直接序列化复用。
2. **Admin WebUI（`v3/admin-webui/`）四层选路与自愈可观测升级**（严格保持各子模块 `< 560` 行门禁）：
   - **三段式溢出拓扑流向条（`app/views/routes.js` & `dashboard.js`）**：直观展示 `分类池 (Priority Tiers)` → `Default 兜底池` → `Cooldown 复活轮转队列` 的实时容量与当前活跃溢出层级；明确区分“自动健康冷却（参与复活轮转）”与“手动禁用 / 排班窗口外（不参与轮转）”。
   - **候选实时健康与自愈徽标（`app/views/usage/cooldown-view.js` & `providers/inventory.js`）**：展示实时 `in_flight`、本地跳秒冷却剩余倒计时、复活顺位 `#Rank`、连续失败刻度 `streak/3`、退避档位（`0s..30s`）、**`LearnedCompatDenylist` 已自动剥离字段标签**以及最近一次打通复活时间戳。
   - **单请求 Attempt Waterfall 瀑布条（`app/views/usage/attempt-modal.js`）**：将单次请求经历的每一次池降级、冷却候选轮转、400 字段剥离原地重发、退避等待毫秒数与最终复活打通（或满 `3/3` 终态报错）渲染为一目了然的横向时间轴瀑布条，并提供一键复制脱敏 Flight Record 复现包按钮。

---

## 三、分步执行里程碑与硬门禁验收矩阵

| 里程碑 | 核心交付内容 | 预期净减生产行 | 必过验收门禁命令 |
| :--- | :--- | ---: | :--- |
| **WS-0：分支建立与基线门禁确认** | 基于 `origin/main` (`57aa0796cb`) 创建独立 worktree 与分支 `codex/p5-ablation-proxy-excellence-20261130`；将本蓝图同步归档至分支内 `docs/audits/2026-11-30-phase5-ablation-and-proxy-excellence-blueprint.md` | `0` | `npm run verify:repo-sanity && node v3/scripts/architecture/run-declarative-gates.mjs` |
| **WS-2：热路径校验/SHA/分词克隆消融（先行减重）** | 替换 `token_estimation.rs` 的 `tiktoken-rs` + `body.clone()` 并移除依赖；清退 `provider-compat-core` 热路径 `Sha256`；预计算 `health/persistence.rs` scope 指纹；瘦身 `resp_chat_process_03_governed.rs`（移除 `DuplicateKeyVisitor` 常态扫描）、`req_inbound_02_normalized.rs`、`validate.rs` 与动作门禁 | `5,500 ~ 7,500` | `CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs -p provider-compat-core -p routecodex-v3-config -p routecodex-v3-provider-responses -p routecodex-v3-runtime` |
| **WS-1：统一执行骨架、SSE 树收敛与去 Value 装箱仪式** | 落地 `V3UnifiedAttemptSkeleton` 合并 Direct 与四协议 Relay 循环；收敛五套 SSE 树并打通同构 `Bytes` 直通；消融进程内冗余 `Operator::execute(Value)` 包装与手写出站投影；拆分超长文件内联 `#[cfg(test)]` 至独立 `tests.rs`；同步架构 YAML 图谱 | `11,000 ~ 15,000` | `CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs -p routecodex-v3-sse -p routecodex-v3-runtime -p routecodex-v3-server && node v3/scripts/architecture/verify-v3-module-boundaries.mjs && node v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs` |
| **WS-3：声明式双向兼容、400 自愈重试与按需 Flight Recorder** | 收敛 `CompatProfileSpec`；压缩四处错误策略代码；新增 400/422 未知参数动态剥离自愈（`LearnedCompatDenylist`）与 401 OAuth 单航次刷新重放 + 红绿回归单测；落地 2xx 零克隆 + 异常全息 Flight Recorder | `6,000 ~ 8,500` | `CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs -p provider-compat-core -p routecodex-v3-error -p routecodex-v3-oauth -p routecodex-v3-debug -p routecodex-v3-runtime -p routecodex-v3-server` |
| **WS-4：确定性资源回收、Lifecycle/Hooks 瘦身与全景路由呈现** | 修复 `transport.rs:2107` 客户端复用；打通下游断连 `0ms` 上游流/退避取消；落地 `BoundedTtlMap` 与 `DiskRingQuota`；用 `chrono` 替换 `hooks` 手写日历并精简 `lifecycle`；统一 `V3RoutingTopologyProjection` 并完成 Admin WebUI 三段溢出流向条、自愈徽标与 Attempt Waterfall 瀑布图 | `5,000 ~ 7,500` | `CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs --workspace && npm run verify:repo-sanity && npm run verify:fs-governance && node v3/scripts/architecture/run-declarative-gates.mjs`（含 `v3/admin-webui/tests/` 全绿） |
