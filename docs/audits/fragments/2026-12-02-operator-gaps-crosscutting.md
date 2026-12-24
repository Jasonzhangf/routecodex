
# 算子缺口审计片段：错误链之外的横切关注点

- **审计类型**：只读审计（未修改任何产品代码；本文件为唯一写入）
- **基线**：`main` @ `38aef46757`（本片段所有行号均在 `38aef46757` 上复核）
- **范围**：协议检测、认证（oauth / active-key / api-key）、速率限制与容量、日志/追踪/观测（logging / tracing / request_id / live_snapshot），以及 `docs/architecture/dagpipe/graphs/` 与 `dagpipe/*.graph.json` 下 9 张非 request/response/error 图的实现真伪判定
- **前置说明**：本片段**不重复审计错误链**（基线已覆盖）。本仓**没有** `detect_protocol` / `protocol_detect` / `infer_protocol` / `detect_endpoint_kind` / `EndpointKind` 这些字面符号（`grep -rn ... v3/crates/ --include=*.rs | wc -l` = **0**），协议检测的真实形态分散在 4 个字面实现里（见 A 表 XCUT-A-01…04）。

> ⚠ **一项对基线的复核提示**：在判定第 5 张图时本片段发现 err01..err06 **并不存在 `impl Operator`**（`grep -n "impl Operator\|pipeline_runtime" .../operators/err0*.rs | wc -l` = **0**），它们只是注册在白名单里的普通函数、且 `precompiled.rs` **没有 `run_precompiled_error_graph`**。这与基线「错误链 6/6 完成」的措辞存在张力。详见 **C.0.3**。本片段不越界重审错误链，只把证据留档。

---

## 核心结论（先给判定）

| 结论 | 判定 |
|---|---|
| **协议检测**：有几处独立实现 | **4 处字面重复的「端点→协议」实现**：`config/types.rs:1018/1178` 权威实现 + `console/impl_bulk.rs:1663` + `runtime/diagnostics.rs:575` + `virtual-router/lib.rs:741`。Gemini `:streamGenerateContent` 判定另有 **10 处生产实现**，其中只有 `v3_direct_gemini_codec.rs:26+356` 是正确形态（常量 + `split('?')`），其余 9 处各写一遍 |
| **认证**：三者的形态 | oauth `resolver.rs:14-25` = **真状态机**（`rejected_refresh_failure: Option<(Generation, Instant, Error)>` 三元缓存 + 跨进程文件锁 `:115-180`）；active-key `target/active_keys.rs:122` `V3ActiveKeySelectionState` = **真状态机**（`Pool` 8 字段 + `from_file` 持久化），且**已被登记为 operator**（`dags/v3.active_key_selection_control.graph.json:45`）但**全仓 0 个 `impl Operator`**；api-key 选择 = **纯函数分类器**（`error/active_keys.rs:86/133`），无状态 |
| **速率/容量 6 个文件**：几个状态机 | **不是 6 个状态机，也不是 1 个状态机的 6 个切面 —— 是 1 个 store 域的 6 个不同投影/决策层**。`provider_action_gate.rs`（1115 行）= 独立真状态机但**生产 0 消费者**；`provider_probe_lifecycle.rs`（478 行）= 调度器（`#[cfg(test)]` 占 3 处）；`execution_control.rs`（1170 行）= 请求作用域黑板（10 字段）；`attempt_recovery.rs`（542 行）= 2 个一次性 flag；`provider_precool_hold.rs`（140 行）= 纯投影；`provider_cooldown_rescue.rs`（146 行）= **全文 `#[cfg(test)]`，生产 0 路径**。**关键发现：cooldown 状态字段的权威写入全部在 `routecodex-v3-provider-responses` crate，runtime 侧 6 个文件无一份自持 cooldown 状态** |
| **日志/观测**：`capture_v3_*_response` 的形态 | **6 份平行 fn + 2 份内联**，`"object": "routecodex.v3.client_response_snapshot"` 字面量 **7 处**、`persist_v3_codex_sample_payload` **19 处**、`capture_raw_response` **3 处调用**；差异仅 `source` 字符串与 `bodyKind`。**最值得抽算子的一处** |
| **9 张既有 graph.json 的实现真伪** | 9 张图 **59 个节点**：**真 `impl Operator` 仅 2 个**（`govern_chat_response` / `frame_committed_client_response`）；**12 个裸函数伪装**；**5 个「白名单内但裸函数」**（err01..err05）；**39 个 0 命中**（仅登记未实现）。`dagpipe graph validate` 9 张全 VALID，但**静态拓扑校验不校验 operator 实现存在性** |
| **`provider-cooldown-recovery.graph.json`**（9 节点） | **9/9 仅登记未实现**（9 个 operator 名逐项 0 命中；底层能力以完全不同的名字存在于 `execution_control.rs:335/383/410` 与 `provider-responses/health/probe_schedule.rs`） |
| **`v3.provider_usage_*` 3 张图**（4+6+4 节点） | **14/14 仅登记未实现**（`resolve_provider_usage_work` / `persist_provider_usage_facts` / `aggregate_provider_usage` 等全部 0 命中） |
| **候选算子计数** | **12 个（P0×1 / P1×4 / P2×4 / P3×2，另 XCUT-GAP-11 已并入 GAP-01）**，另 5 条反向「不该抽」结论（XCUT-NA-01…05） |

---

## A. 横切关注点现状总览表

| # | 关注点 | 实现位置（文件:行号） | 是否算子化 | 重复度 |
|---|---|---|---|---|
| **XCUT-A-01** | 端点路径 → entry_protocol 权威映射 | `config/types.rs:1018` `V3HubV1Manifest::entry_protocol_binding_for_endpoint` + `types.rs:1178` `entry_protocol_endpoint_pattern_matches`（`/v1beta/models/:model/generateContent` 通配） | **否**（无 `impl Operator`，但已注册在 request/response/error 三张图外的 `provider-multi-interface-wiring.graph.json:5` 为裸路径） | **1 写 + 3 重复**（见 XCUT-GAP-01） |
| **XCUT-A-02** | 端点路径 → entry_protocol 控制台标签 | `server/console/impl_bulk.rs:1663-1674` `format_v3_console_entry_protocol_label`（12 行 match） | 否 | 字面复制 XCUT-A-01 的枚举；另加 `value => value` 兜底 |
| **XCUT-A-03** | 端点路径 → entry_protocol（runtime 内联版） | `runtime/diagnostics.rs:575-593` `entry_protocol_from_endpoint`（17 行独立函数） | 否 | 字面复制 XCUT-A-01 的 4 分支判定（`/v1/messages` → anthropic、`/v1/chat/completions` → openai_chat、`/v1beta/models/*{generateContent,:generateContent,:streamGenerateContent}` → gemini、`_` → responses） |
| **XCUT-A-04** | 端点路径 → entry_protocol（virtual-router 内联版） | `virtual-router/lib.rs:741-760` `protocol_from_endpoint`（返回 `String`） | 否 | 字面复制 XCUT-A-01；额外接受 `"responses"` / `"anthropic"` / `"gemini"` / `"openai_chat"` 等已是协议名的输入并兜底 `value.trim_matches('/').replace('/', "_")` |
| **XCUT-A-05** | Gemini stream 后缀判定 | **10 处生产实现 + 1 处已存在的正确形态**：① `config/types.rs:1189`（3 元后缀数组）② `runtime/diagnostics.rs:584`（3 元后缀数组）③ `runtime/hub_v1/skeleton/relay_runtime_core.rs:1082`（`ends_with`）④ `runtime/hub_v1/codecs/gemini/gemini_relay_runtime.rs:1060`（3 元后缀数组）⑤ `runtime/hub_v1/codecs/gemini/gemini_relay_runtime.rs:495`（**URL 构造侧**的 `match stream_intent`）⑥ `runtime/kernel/v3_direct_gemini_codec.rs:26` `const GEMINI_STREAM_GENERATE_CONTENT` ⑦ `runtime/kernel/v3_direct_gemini_codec.rs:356-361` `gemini_endpoint_binding`（**最正确的形态**：`split('?')` + 复用常量）⑧ `server/endpoint_handlers.rs:139`（`ends_with`）⑨ `server/lib.rs:2036`（`ends_with`）⑩ `server/executors.rs:850`（`split('?')` + `ends_with`）⑪ `server/console/impl_bulk.rs:1670`（字面路径 match） | 否 | **10 处判定 + 1 处 URL 构造**；其中**只有 ⑥⑦ 两处是正确形态（常量 + split('?')）**，⑧⑨③ 未处理 query string、①③④⑪ 各自维护独立字面量、② 与 ① 完全同构 |
| **XCUT-A-06** | WebSocket 升级 + `openai-beta` 头校验 | `server/websocket.rs:28-32` 用**硬编码 `"/v1/responses"`** 调 `entry_protocol_binding_for_endpoint`（而非请求真实 path）→ `:90` `has_responses_websocket_beta(&headers)`（定义 `:838-847`，校验 `openai-beta: responses_websockets=2026-02-06`）→ `:86` 提示 `WebSocket upgrade is required for GET /v1/responses`。对比 `server/lib.rs:1874-1880` HTTP 侧用 `request.uri().path()` | 否 | 单点实现；但**硬编码 path 与 lib.rs 的实际 path 提取形成不对称** |
| **XCUT-A-07** | 请求体形状 → history field（`input` / `messages` / `contents`） | `runtime/hub_v1/req_inbound_02_normalized.rs:36-56` `v3_hub_inbound_history_field`（单一 owner，注释原文 "The single decision"） | 否（未接 graph） | 唯一实现；消费方 `:84-107`（`Responses` 双字段合并） + `:118-140`（Anthropic→Responses semantic） |
| **XCUT-A-08** | OAuth refresh 状态机 | `oauth/resolver.rs:14-20` `IdentityState { credential, rejected_refresh_failure: Option<(Generation, Instant, Error)> }` + `:232` `resolve_oauth<C>(declaration, rejected, client)` **5 个状态转移**（`:255` 缺凭据 / `:261` 拒绝代际过期 / `:265` 重试窗口短路 / `:273` 主动刷新 / `:287` 失败缓存）+ 双重锁（`:244` 进程内 `identity_lock` + `:250` 跨进程 `StoreFileLock`（`:117`））+ `:561` `needs_refresh` + `:572` `refresh_credential` | **否**（**真状态机**：输入 `rejected: Option<&Generation>`、输出 `V3OAuthResolution`、`:185` 有 `V3OAuthRefreshClient` mock 注入点 —— 算子边界已天然存在） | 唯一实现 |
| **XCUT-A-09** | Active-key 队列选择 | `target/active_keys.rs:121-126` `V3ActiveKeySelectionState { store: Mutex<Store>, persistence: Mutex<()>, path: Option<PathBuf> }` + `:128-135` `Store { pools, provider_accounts, retained, tick, persistence_error }` + `:230-236` `Pool` + `:275` `from_file` 持久化 + `:571` `release` / `:597` `snapshot` 两动作 | **已登记未算子化**：`dags/v3.active_key_selection_control.graph.json:45` 把它登记为 `routecodex.v3.target.V3ActiveKeySelectionState` 节点（`:53` 注明 `snapshot`/`release` 是其动作），但全仓 `impl Operator`（手写 4 处 + 宏生成 8 处）**均不涉及本符号** | 唯一实现 |
| **XCUT-A-10** | API key 失败分类 + 恢复决策（纯函数） | `error/active_keys.rs:86-131` `classify_v3_active_key_failure` + `:133-160` `plan_v3_active_key_recovery` + `:15-37` `is_v3_account_rotation_failure` | 否（**纯函数，不该抽**，见 XCUT-NA-01） | 唯一实现 |
| **XCUT-A-11** | Provider secret 解析 + auth carrier | `provider-responses/provider_auth.rs:20-65` `resolve_secret` / `resolve_provider_auth`；`transport/request_metadata.rs:14-25` `V3ProviderHttpAuthCarrier { ExistingBearer, GeminiApiKey }`；`transport.rs:517-532` `apply_anthropic_messages_compat_headers`（内联 3 分支）；`transport.rs:2297-2309` discovery 侧又一遍 3 分支（`anthropic`/`gemini`/`_`） | 否 | **2 写**（业务侧用 enum，discovery 侧内联 match） |
| **XCUT-A-12** | Session 作用域限速闸（provider-action-gate） | `runtime/provider_action_gate.rs:220-247` `V3ProviderActionGateState`（8 字段）+ `:141-146` `V3ProviderActionGateMode { Isolated, Medium, Sustained }` + `:570-620` `record_failure_with_minimum_delay_locked` + `:903-911` `mode_delay_ms` | 否（**真状态机，且有生产消费者**：`V3ProviderFailureRuntimeHealth.action_gate`（`provider_failure_runtime_policy.rs:1129`）→ `record_provider_success`（`provider_failure_runtime_policy_health.rs:802`）/ `record_failure_with_minimum_delay`（`:854`）→ 上游调用链 `record_post_commit_provider_stream_failure_from_source_for_interface`（`:950`）→ **生产调用点 `gemini_relay_runtime.rs:819` 与 `openai_chat_relay_runtime.rs:621`**（SSE 提交后 provider 失败） | 唯一实现（**非 0 消费者**） |
| **XCUT-A-13** | Provider 冷却复活探针（后台） | `runtime/provider_probe_lifecycle.rs:200-207` `V3ProbeInitiation` 5 状态 + `:314-377` `aggregate_provider_probe_scheduler` + `:379-412` `managed_probe`；底层 `provider-responses/provider_cooldown_probe.rs:22-60` `V3ProviderCooldownProbeState`（`blocked_until_ms`/`next_probe_at_ms`/`probe_interval_ms`/`probe_failure_count`/`long_probe_backoff` 5 状态字段） | 否（**真状态机**） | 唯一实现（状态字段集中，无跨文件重复） |
| **XCUT-A-14** | Cooldown 到期判定 | **单一权威**：`provider-responses/health/probe_schedule.rs:234-330` + `health/runtime_projection.rs:145-203`。5 处 `blocked_until_ms.is_some_and(|u| u > now_ms)` / `next_probe_at_ms.is_some_and(|d| d <= now_ms)` 形式全部在此两个文件 | 否（**单一权威，不该抽**，见 XCUT-NA-02） | 1 写 |
| **XCUT-A-15** | Request 级 attempt 控制黑盒 | `runtime/execution_control.rs:157-195` `V3RequestExecutionControl`（10 字段：`failure` / `upstream_stream_rotation_failed` / `attempt_budget` / `refill_excluded_candidates` / `business_recovery_trial` / `compaction_generation` / `recovery_episodes` / `flight_record` / `wire_dispatch_ordinal` / `image_history`）+ `:338-435` business-recovery trial 方法族 | 否（**不是状态机，是请求作用域黑板**） | 唯一实现 |
| **XCUT-A-16** | Candidate-local wire replay | `runtime/attempt_recovery.rs:54-99` `Episode { compat_replay_used: bool, oauth_replay_used: bool }`（两个一次性 flag）+ `:100-131` `ReplayTemplate::build`（数据构造） | 否（**不该抽**，见 XCUT-NA-03） | 唯一实现 |
| **XCUT-A-17** | Provider 失败记录投影 | `runtime/provider_precool_hold.rs:1-140` `defer_provider_health_action`（构造 `V3ProviderFailureRecord { state, failure_count, cooldown_until_ms, reason }`） | 否（**纯投影，不该抽**，见 XCUT-NA-04） | 唯一实现 |
| **XCUT-A-18** | Cooldown rescue 探针批量触发 | `runtime/provider_cooldown_rescue.rs`（**全 146 行 `#[cfg(test)]`**，`:7` 与 `:14` 两处标注；`provider_failure_runtime_policy.rs:2516` 通过 `include!` 拉进来仅用于测试）。生产代码里 `run_exhaustion_rescue_probes` / `run_cooldown_rescue_probes_for_candidates` **不存在** | — | **1 写，且只在测试里** |
| **XCUT-A-19** | Request ID 分配 | `server/request_identity.rs:3-53` `allocate_v3_console_request_id` / `allocate_v3_console_request_identity` / `next_v3_console_request_identity`；`server/request_id.rs:32+` `V3RequestIdCounter`（持久化状态） | 否 | 唯一实现；11 个调用点全部形如 `match allocate_v3_console_request_id(&state, &path, None) { Ok, Err(response) => return *response }`，该样板在 `lib.rs:1882/1906/1924/1944`、`websocket.rs:34/58/76/91`、`frames/http_json.rs:433/458` 共 **10 处**（见 XCUT-GAP-05） |
| **XCUT-A-20** | Client transport 观测 | `server/client_transport_observation.rs:33-142` `V3ClientTransportObservation`（`socket_accepted` / `request_admitted` / `request_identified` / `response_prepared` / `response_discarded` / `response_prepared_discarded` 事件 emit） | 否（单点 emit，无重复） | 唯一实现 |
| **XCUT-A-21** | Protocol plan / relay handoff trace 合并 | `server/endpoint_trace.rs:36-88` 5 个 merge/prepend 函数 + `:73` `merge_v3_direct_handoff_provider_failure_events` + `:86` `merge_v3_relay_handoff_provider_failure_events_into_direct_frame` | 否 | **2 写近似**：`:73` 与 `:86` 仅参数类型（`V3ResponsesRelayRuntimeOutput` vs `V3Server16HttpFrame`）不同，函数体完全同构（`observability.provider_failure_events` 的 append 合并） |
| **XCUT-A-22** | 客户端响应快照捕获 | 6 个平行 fn：`capture_v3_responses_relay_response` (`live_snapshot.rs:640`) / `capture_v3_openai_chat_relay_response` (`:688`) / `capture_v3_anthropic_relay_response` (`:951`) / `capture_v3_gemini_relay_response` (`:994`) / `capture_v3_responses_direct_response` (`:1515`) / `capture_v3_foundation_runtime_response` (`live_snapshot_projections.rs:13`)；+ `executors.rs:212` 第 7 份；+ `runtime/kernel/direct_protocol_plan.rs:349` 第 8 份 | 否（**最值得抽的一处**，见 XCUT-GAP-04） | **7-8 写** |
| **XCUT-A-23** | 投影丢弃记录 | `runtime/projection_drop_log.rs:26` `V3ProjectionDropRecord` + `:58` `new` / `:82` `new_response_drop` / `:106` `to_json_line`；`:118` `V3ProjectionDropContext` + `:134` `new` / `:209` `restamp_and_emit` / `:234` `restamp_response_and_emit`（**request/response 双 emit owner，非单一**）；`:277` 文件 append | 否（**已是最小形态，不该抽**，见 XCUT-NA-05） | **1 处逻辑，2 个 emit 入口**（`request`/`response` 各一，参数类型不同但函数体同构） |
| **XCUT-A-24** | Provider usage 持久化 | `debug/observability_store.rs:287-1338` `V3ProviderUsagePersistenceStore`（`open`/`append_fact`/`persist_row_before_detail`/`ensure_statistics_coverage`/`backfill_detail`/`flush`/`close_generation` 7 方法）；server 侧调度 `server/webui_observability/persistence.rs:512` `run_v3_webui_observability_persistence_writer` + `:580` close_generation | **仅登记未算子化**：`graphs/v3.provider_usage_persistence.graph.json` 与 `v3.provider_usage_persistence_closeout.graph.json` 声明的 10 个 operator 全 0 命中 | 唯一实现（未算子化但已有强边界） |
| **XCUT-A-25** | Provider usage 查询聚合 | `admin/api/observability/provider_usage.rs:42-500` `ProviderUsageQuery`（`from_params` / `resolve_range`）+ `:254-403` `UsageAccumulator`（`add_request` / `add_success` / `add_attempt` / `add_usage` / `finish`）+ `:493-599` `ProviderUsageSourceFilters`（`matches` / `uses_retained_scope`） | **仅登记未算子化**（`graphs/v3.provider_usage_query.graph.json` 4 个 operator 全 0 命中） | 唯一实现 |
| **XCUT-A-26** | **「6 个速率/容量文件」的真实结构（Q3 直接答案）** | **不是 6 个独立模块，是 1 个 impl 的 6 个 `include!` 分片**：`provider_failure_runtime_policy.rs` 经 `:1358` `include!("provider_failure_runtime_policy_health.rs")`、`:1359` `include!("provider_precool_hold.rs")`、`:2516` `include!("provider_cooldown_rescue.rs")`、`:2517` `include!("provider_probe_lifecycle.rs")`、`:2584` `include!("..._events.rs")`、`:2586` `include!("..._configured.rs")` 拼成同一个 `impl V3ProviderFailureRuntimeHealth`。**共享状态只有 1 个 6 字段 struct**：`V3ProviderFailureRuntimeHealth { store: V3ProviderHealthStore, action_gate: V3ProviderActionGate, probe_owner: Arc<Mutex<Option<V3ManagedProbeSender>>>, observation_clock: Option<Arc<dyn V3ProviderHealthObservationClock>>, turn_limits: Arc<Mutex<V3ConversationTurnLimits>>, learned_compat: Arc<Mutex<BTreeMap<..>>> }`（`provider_failure_runtime_policy.rs:1127-1135`）。`execution_control.rs` 与 `attempt_recovery.rs` 则在**另一个模块**，通过方法参数 `&V3RequestExecutionControl` 传递（`provider_failure_runtime_policy_health.rs:25/48/94`、`account_rotation.rs:28/55/118`） | — | **Q3 结论：是 1 个状态机的 6 个切面（共享 6 字段 struct + 2 个外挂请求作用域黑板）**；cooldown 状态字段不在 runtime，全部在 `routecodex-v3-provider-responses` crate |

---

## A.1 Q3 直接答案：速率/容量 6 个文件是「1 个状态机的 6 个切面」

**结论：不是 6 个独立状态机，也不是 6 个并列模块。是 1 个共享 `V3ProviderFailureRuntimeHealth` 的 impl，被 `include!` 拆成 6 个物理文件。**

### 共享状态（唯一）

```rust
// v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy.rs:1127-1135
pub struct V3ProviderFailureRuntimeHealth {
    store: V3ProviderHealthStore,                       // ← cooldown / probe / 计数的唯一权威
    action_gate: V3ProviderActionGate,                   // ← 限速闸（见下）
    probe_owner: Arc<Mutex<Option<V3ManagedProbeSender>>>, // ← 后台 probe 任务所有权
    observation_clock: Option<Arc<dyn V3ProviderHealthObservationClock>>,
    turn_limits: Arc<Mutex<V3ConversationTurnLimits>>,
    learned_compat: Arc<Mutex<BTreeMap<String, Arc<LearnedCompatDenylist>>>>,
}
```

**6 条 `include!`（拼成同一个 `impl V3ProviderFailureRuntimeHealth`）**：

| 行号 | 文件 | 行数 | 职责 |
|---|---|---|---|
| `provider_failure_runtime_policy.rs:1358` | `provider_failure_runtime_policy_health.rs` | — | 成功/失败记录、probe 调度、action_gate 转发 |
| `:1359` | `provider_precool_hold.rs` | 140 | `defer_provider_health_action` —— 纯投影 `V3ProviderFailureRecord` |
| `:2516` | `provider_cooldown_rescue.rs` | 146 | **全文 `#[cfg(test)]`**，批量 rescue probe（**生产 0 路径**） |
| `:2517` | `provider_probe_lifecycle.rs` | 478 | 后台 probe 调度器（`#[cfg(test)]` 3 处） |
| `:2584` | `provider_failure_runtime_policy_events.rs` | — | 事件投影 |
| `:2586` | `provider_failure_runtime_policy_configured.rs` | — | 配置态构造 |

**另两个文件在别的模块**，通过方法参数 `&V3RequestExecutionControl` 传递：
- `execution_control.rs`（1170 行）：`V3RequestExecutionControl` 10 字段 **请求作用域黑板**（`failure` / `stream_rotation_failed` / `attempt_budget` / `refill_excluded` / `business_recovery_trial` / `compaction_generation` / `recovery_episodes` / `flight_record` / `wire_dispatch_ordinal` / `image_history`）——**不是状态机，是 per-request 可变槽位集合**
- `attempt_recovery.rs`（542 行）：`Episode { compat_replay_used: bool, oauth_replay_used: bool }` —— **两个一次性 flag**

### 职责边界与共享字段实证

```
provider_action_gate.rs (1115 行)        ← 独立 HashMap 状态，唯一共享点 = V3ProviderFailureRuntimeHealth.action_gate 字段
  ↑ 读：record_provider_success (:802) / record_failure_with_minimum_delay (:854)
  ↑ 上游：record_post_commit_provider_stream_failure_from_source_for_interface (:950)
  ↑ 生产入口：gemini_relay_runtime.rs:819 / openai_chat_relay_runtime.rs:621
  → 不读 store，不读 probe_owner，不读 execution_control  ← **真正独立**

execution_control.rs                    ← 与其余 5 个文件**无共享字段**，仅方法参数传递
  → 被 provider_failure_runtime_policy_health.rs:25/48/94 与 account_rotation.rs:28/55/118 以参数接受
  → 与 provider_action_gate 的交集 = 0（grep 验证见下）

attempt_recovery.rs                     ← 只读 execution_control.recovery_episodes / flight_record
  → 不读 store / action_gate / probe_owner
```

### cooldown 状态字段的权威归属（关键，直接推翻"多个状态机各自维护 cooldown"的假设）

```bash
$ grep -rn "cooldown_until_ms\|next_probe_at_ms\|blocked_until_ms" \
    v3/crates/routecodex-v3-runtime/src --include=*.rs | grep -v tests
# provider_precool_hold.rs:28, 59, 105, 125, 137   ← 全部是「从 store 的 projection 读」，无一写入
# provider_failure_runtime_policy.rs:1071, 1279     ← 全部是「转发给 store」
# 其余 4 个文件：0 命中
```

**结论：runtime 侧 6 个文件没有一份自持 cooldown 状态。** 权威写入只在 `routecodex-v3-provider-responses` crate 的 `health/probe_schedule.rs` + `provider_cooldown_probe.rs`。因此「cooldown 到期判定各写多份」这个担心的答案是 **否**——全仓 5 处 `blocked_until_ms.is_some_and(...)` 形式全部在 `provider-responses/health/probe_schedule.rs:306-310` 与 `health/runtime_projection.rs:145,152,181,203`，**不存在跨文件重复**。

### 一个真实的「双 API 只用一个」缺陷（不是重复，是冗余）

```bash
$ grep -rn "record_failure_and_wait" v3/crates/ --include=*.rs | grep -v action_gate.rs
# tests/provider_action_gate_contract.rs:73, 320, 325   ← 仅测试
```
`provider_action_gate.rs` 同时提供 `record_failure_with_minimum_delay`（同步，**生产在用**）与 `record_failure_and_wait`（异步等待，**仅测试**）。后者含 `waiter_queue` + `watch::Sender` 通知机制（`:220-247` 的 `V3ProviderActionGateState` 第 8 字段），**生产从不触发**。这是一处可清理的 API 冗余，不是算子化候选。

---

## A.2 Q4 直接答案：日志/追踪/观测是「观测投影管道」的重复吗？

**结论：是，但只在「客户端响应快照」一处形成真正的跨协议重复；其余观测点要么已是单点，要么是同文件内同构的两个 emit 入口（不跨文件）。**

### 证据 1：客户端响应快照（真正的重复，7-8 写，详见 XCUT-GAP-04）

```bash
$ grep -rn '"object": "routecodex.v3.client_response_snapshot"' v3/crates/ --include=*.rs | grep -v tests
# live_snapshot.rs:154  (persist_terminal — SSE 分支)
# live_snapshot.rs:750  (capture_v3_openai_chat_relay_response — json 分支)
# live_snapshot.rs:964  (capture_v3_anthropic_relay_response)
# live_snapshot.rs:1012 (capture_v3_gemini_relay_response)
# live_snapshot.rs:1530 (capture_v3_responses_direct_response)
# executors.rs:212                              (openai_chat direct 内联)
# kernel/direct_protocol_plan.rs:433            (Direct dry-run 投影)
```
**7 处同一语义、同一 `json!` 形状，仅 `source` 字符串 + `bodyKind` 不同**。这就是 Q4 所问的「同一语义在不同协议/不同路径各记一次」的**典型样本**。每处 30-60 行，**约 175-200 行重复**。

### 证据 2：`persist_v3_codex_sample_payload` 调用样板（18-19 处）

```bash
$ grep -rn "persist_v3_codex_sample_payload(" v3/crates/ --include=*.rs | grep -v tests | wc -l
# 19  (定义 1 + 调用 18)
```
每处 8-12 行 `if let Err(error) = persist_v3_codex_sample_payload(...) { return Some(foundation_output_response(project_v3_debug_failure("V3Debug03RawResponseCaptured", V3DebugError::Sink(error)))); }` 样板 —— **18 处 × ~10 行 = 180 行样板**。与证据 1 叠加后，**观测管道重复量约 350-400 行**。

### 证据 3：`endpoint_trace.rs` 的 handoff 合并 2 写（详见 XCUT-GAP-10）

```
:73-85  merge_v3_direct_handoff_provider_failure_events(&mut V3ResponsesRelayRuntimeOutput, ...)
:86-97  merge_v3_relay_handoff_provider_failure_events_into_direct_frame(&mut V3Server16HttpFrame, ...)
```
**函数体逐字符同构**（`observability.get_or_insert_with(Default::default)` → `merged.append(&mut observability.provider_failure_events)` → 赋回），仅参数类型不同。**25 行 → 12 行的 trait 抽取机会**。

### 反例 1：`diagnostics.rs` 的 `provider_target_status_snapshot` 多次调用（不是重复）

```
:402, :413, :448, :462  都是调 provider_target_status_snapshot，但分别处理
  - 无 pool 兜底
  - forwarder-level
  - pool-level
  - 命名 interface
```
**这是同文件内的多分支投影，不是跨文件重复**，且每个分支有独立语义（`route_pool_status_snapshot:206` / `forwarder_status_snapshot:260` / `provider_target_statuses:391` 各有 owner）。**判定：不抽**。

### 反例 2：`client_transport_observation.rs`（单点 emit，无重复）

```
:60 admitted / :81 prepared / :105 wrote / :113 emit
```
**唯一 emit 点**，`socket_accepted` → `request_admitted` → `request_identified` → `response_prepared` → `response_discarded` → `response_prepared_discarded` 事件序列在同处发出。**判定：不抽**。

### 反例 3：`projection_drop_log.rs` 的两个 emit 入口（详见 XCUT-NA-05）

```
:209 restamp_and_emit            (request drop)
:234 restamp_response_and_emit   (response drop)
```
**同构但语义不同**（`stage` / `bodyKind` / `client_original` 处理不同）。文件注释（`:1-11`）明确不变量「stage 3 不得报错、不得混入 debug 日志」。**判定：不抽**——抹平两入口差异会引入回归风险。

### Q4 综合判定

| 观测点 | 重复度 | 是否可算子化 | 候选点 |
|---|---|---|---|
| 客户端响应快照 `capture_v3_*_response` | **7-8 写** | ✅ **强候选** | **XCUT-GAP-04（P1）** |
| `persist_v3_codex_sample_payload` 样板 | 18 处 | ✅ **强候选**（与 GAP-04 合并） | **XCUT-GAP-04（P1）** |
| `endpoint_trace.rs` handoff 合并 | 2 写 | ✅ 弱候选（trait 抽取，25→12 行） | **XCUT-GAP-10（P3）** |
| `projection_drop_log` request/response emit | 2 写 | ❌ 不该抽（语义差异 + 不变量） | XCUT-NA-05 |
| `diagnostics.rs` 多分支投影 | 多调用，同文件 | ❌ 不该抽（已是最小形态） | — |
| `client_transport_observation` | 1 写 | ❌ 不该抽（已是单点） | — |
| `request_id` 分配样板 | 11 处 | ✅ 候选（helper 化，无需算子） | **XCUT-GAP-05（P2）** |

**总计：Q4 关联的候选算子 3 个（GAP-04 / GAP-10 / GAP-05），可去重约 380-430 行。**

---

## A.3 Q1 直接答案：协议检测的 4 种入口 + 是否 server/runtime 各写一遍

### 4 种入口（全部实证到函数）

| # | 入口维度 | 实现位置 | 形态 |
|---|---|---|---|
| **1** | **HTTP endpoint path → entry_protocol** | 权威：`config/types.rs:1018` `entry_protocol_binding_for_endpoint` + `:1178` `entry_protocol_endpoint_pattern_matches`（**manifest 驱动，`/v1beta/models/:model/generateContent` 通配**）<br>消费方：`server/lib.rs:1874-1880`（`request.uri().path()`）、`server/websocket.rs:28-32`（**硬编码 `"/v1/responses"`**） | 函数 + 静态表 |
| **2** | **WebSocket 升级 + `openai-beta` 头** | `server/websocket.rs:90` → `:838-847` `has_responses_websocket_beta`（校验 `openai-beta: responses_websockets=2026-02-06`）；`:86` 强制 `WebSocket upgrade is required for GET /v1/responses` | 单一函数，**不做协议推断**（WS 恒为 responses） |
| **3** | **请求体形状 → history field** | `runtime/hub_v1/req_inbound_02_normalized.rs:36-56` `v3_hub_inbound_history_field(entry_protocol, payload) -> V3HubInboundHistoryField`（`ResponsesDual` / `Messages` / `Input` / `Contents`）。注释原文：`"The single decision that maps a request to the field inbound will read as the conversation history. Owned here so the canonicalizer and the refill continuation construction cannot diverge."` | **唯一 owner，已显式声明单点**，无重复 |
| **4** | **Header（`openai-beta`）→ 是否流式** | `server/lib.rs:2035-2037` `v3_request_wants_sse(&request_headers, &payload.value) \|\| (entry_protocol == "gemini" && path.ends_with(":streamGenerateContent"))` | 内联布尔表达式，**未抽函数** |

### server 与 runtime 是否各写一遍？—— **是，3 处重复（不是 2 处）**

| 层 | 文件:行号 | 函数 | 返回类型 | 分支数 |
|---|---|---|---|---|
| **权威（config crate）** | `config/src/types.rs:1018` (+`:1178`) | `entry_protocol_binding_for_endpoint` / `entry_protocol_endpoint_pattern_matches` | `Option<&V3EntryProtocolBindingManifest>` | manifest 驱动 + Gemini 通配 |
| **runtime 内联** | `runtime/src/diagnostics.rs:575-593` | `entry_protocol_from_endpoint` | `&str` | 4 分支 `starts_with` |
| **virtual-router 内联** | `virtual-router/src/lib.rs:741-760` | `protocol_from_endpoint` | `String` | Gemini 后缀数组 + 6 字面路径 + 兜底 |
| **server 控制台** | `server/src/console/impl_bulk.rs:1663-1674` | `format_v3_console_entry_protocol_label` | `String` | 4 字面路径 match + `value => value` 兜底 |

**行为分歧实证（已复核）**：`config/types.rs:1190-1196` 要求 Gemini model 段 `!model.contains(':') && !model.contains('/')`；`runtime/diagnostics.rs:580-587` 只做 `starts_with("/v1beta/models/")` + `ends_with(action)`。对 `/v1beta/models/a:b:streamGenerateContent`：**权威返回 `None`，runtime 内联返回 `"gemini"`**。

**结论**：协议检测的「端点→协议」这一核心判定在 **4 个 crate 各写一遍**（`config` / `runtime` / `virtual-router` / `server`），且**语义已有分歧**。这是 Q1 的核心发现，对应 **XCUT-GAP-01（P0）**。请求体形状（入口 3）是**唯一的正确示范**——有注释声明单点 owner，无重复。

---

## A.4 Q2 直接答案：认证三者的实现分布与算子边界判断

### 三者分布

| 关注点 | crate / 文件:行号 | 形态判定 | 算子边界成熟度 |
|---|---|---|---|
| **api key 选择（失败分类）** | `routecodex-v3-error/src/active_keys.rs:86` `classify_v3_active_key_failure` / `:133` `plan_v3_active_key_recovery` / `:15` `is_v3_account_rotation_failure` | **纯函数**（无状态、无副作用、签名清晰） | ❌ **不该算子化**（见 XCUT-NA-01）：抽算子只加一层包装 |
| **oauth token 刷新** | `routecodex-v3-oauth/src/resolver.rs:14` `IdentityState`（2 字段）+ `:232` `resolve_oauth<C>`（5 个状态转移）+ `:185` `V3OAuthRefreshClient`（可 mock）+ `:44` `V3OAuthResolution`（输出） | **真状态机**：输入 `rejected: Option<&Generation>`、输出 `Resolution`、有 mock 注入点 | ✅ **最适合算子化**（XCUT-GAP-03，P1）——**边界已天然存在，只差 `impl Operator`** |
| **active-key 队列选择** | `routecodex-v3-target/src/active_keys.rs:121-126` `V3ActiveKeySelectionState { store: Mutex<Store>, persistence: Mutex<()>, path }` + `:128-135` `Store`（5 字段）+ `:571` `release` / `:597` `snapshot` | **真状态机 + 持久化**：`Pool` 有 `held` / `transitions` / `failures` / `next` / `sessions`，`from_file`（`:275`）持久化 | ✅ **算子化 + 治理闭环**（XCUT-GAP-08，P1）——**已被登记为 operator 但零实现** |

### 三者关系：**没有共享类型**

- `error/active_keys.rs` 的 `classify_v3_active_key_failure` → **请求级 failure class（瞬时）**
- `target/active_keys.rs` 的 `V3ActiveKeySelectionState` → **跨请求持久化队列（长期）**
- 两者**无共享 struct、无互相调用**（`grep "V3ActiveKeySelectionState" v3/crates/routecodex-v3-error/` = 0）

因此**不是「1 个认证状态机的 3 个切面」**，而是 3 个独立关注点，只有后两个是状态机。

### 已登记图逐个 grep 结果（Q2 特别要求：检查「已登记但可能无 Rust 实现」的图）

| 已登记图（`docs/architecture/dags/`） | 声明的 operator 名 | `grep -rn <symbol> v3/crates/` 结果 | 判定 |
|---|---|---|---|
| `v3.active_key_selection_control.graph.json`（5 节点） | `routecodex.v3.admin.resolve_selection_targets` | **3 处命中**（`server/...` admin 路由） | **裸函数伪装**（有路由入口，非 Operator trait） |
| 同上 | `routecodex.v3.admin.send_selection_control` | **3 处命中** | **裸函数伪装** |
| 同上 | `routecodex.v3.server.authorize_active_key_control_peer` | **3 处命中**（`server/...` 认证中间件） | **裸函数伪装** |
| 同上 | `routecodex.v3.target.V3ActiveKeySelectionState`（`:45`，`:53` 注明动作是 `::snapshot` / `::release`） | 符号作为**类型**存在（`target/src/active_keys.rs:122` + runtime 多处使用），但 `grep -rn "V3ActiveKeySelectionState" \| grep -c "define_graph_callback_operator\|impl Operator"` = **0** | **类型名冒充 operator 名的伪装登记** |
| 同上 | `routecodex.v3.admin.project_selection_result` | **3 处命中** | **裸函数伪装** |

```bash
$ for s in resolve_selection_targets send_selection_control authorize_active_key_control_peer project_selection_result; do
    printf "%-42s " "$s"; grep -rn --include=*.rs "$s" v3/crates/ | wc -l
  done
# resolve_selection_targets                         3
# send_selection_control                            3
# authorize_active_key_control_peer                 3
# project_selection_result                          3
$ grep -rn "V3ActiveKeySelectionState" v3/crates/ --include=*.rs | grep -c "define_graph_callback_operator\|impl Operator"
# 0
```

**关键反模式**：`v3.active_key_selection_control.graph.json` 的第 4 节点用**类型名**（`V3ActiveKeySelectionState`）作为 operator 名，而非**动作名**。这是「伪装登记」最隐蔽的形式——`grep` 该名字能命中，因为类型在被用；但**它永远不可能成为 Operator**，因为 Operator 名应当是动作语义。建议改名为 `routecodex.v3.target.active_key_state_transition`。

---

## B. 候选算子卡片

### XCUT-GAP-01：端点路径 → entry_protocol 归一化（**P0**）

- **当前实现路径**：
  - 权威：`v3/crates/routecodex-v3-config/src/types.rs:1018-1026` `V3HubV1Manifest::entry_protocol_binding_for_endpoint` + `:1178-1198` `entry_protocol_endpoint_pattern_matches`（`/v1beta/models/:model/generateContent` 通配，含 3 元后缀数组）
  - 重复 A：`v3/crates/routecodex-v3-server/src/console/impl_bulk.rs:1663-1674` `format_v3_console_entry_protocol_label`（12 行 match，字面路径 `/v1/responses`/`/v1/messages`/`/v1/chat/completions`/`/v1beta/models*`，兜底 `value => value`）
  - 重复 B：`v3/crates/routecodex-v3-runtime/src/diagnostics.rs:575-593` `entry_protocol_from_endpoint`（**17 行独立函数**，4 分支 `starts_with`；**与权威实现同构但完全独立**，两者都不知道对方存在）
  - 重复 C：`v3/crates/routecodex-v3-virtual-router/src/lib.rs:741-760` `protocol_from_endpoint`（返回 `String`；先判 Gemini 后缀数组，再 match 6 个字面路径 + 4 个协议名，兜底 `value.trim_matches('/').replace('/', "_")`）
- **重复证据（4 处，共 51 行）**：
  - `sed -n '1018,1026p;1178,1198p' config/types.rs` → 权威 30 行
  - `sed -n '1663,1674p' server/console/impl_bulk.rs` → 12 行
  - `sed -n '575,593p' runtime/diagnostics.rs` → 19 行
  - `sed -n '741,760p' virtual-router/lib.rs` → 20 行
  - `grep -rn "streamGenerateContent" v3/crates/ --include=*.rs | grep -v tests.rs | grep -v "/tests/"` = **13 行 / 10 文件**（详见 GAP-02）
  - **语义已不一致（可复现）**：权威实现 A 的 `entry_protocol_endpoint_pattern_matches` 要求 model 段**不含 `:` 与 `/`**（`types.rs:1190-1196` 的 `!model.contains(':')`），而 B 只做 `starts_with("/v1beta/models/")` + `ends_with`（`diagnostics.rs:580-587`）。对路径 `/v1beta/models/a:b:streamGenerateContent`：**A → `None`（不匹配），B → `"gemini"`**。这是一处真实的行为分歧，不是措辞差异。
  - **新增端点必须同时改 4 处**，漏改任一即产生「运行时按 gemini 走但控制台标签错」或「virtual-router 分派错」的漂移；且 A 是 **manifest 驱动**（随 `entry_protocol_bindings` 配置变化）、B/C 是**硬编码**，两者在生产上可能返回不同结果
- **建议算子名称**：`routecodex.v3.protocol.resolve_entry_protocol_from_endpoint`
- **算子边界**：
  - **输入**：`{ endpoint_path: &str, hub_manifest: Option<&V3HubV1Manifest> }`（manifest 存在时走权威绑定，否则走静态 fallback）
  - **输出**：`{ entry_protocol: V3HubEntryProtocol | String, matched_by: AuthoritativeBinding | StaticFallback, is_stream_suffix: bool }`
  - **副作用**：无（纯函数）
  - **Whole / Streaming**：Whole
- **收益**：
  - 去重行数算式：`console/impl_bulk.rs:1663-1674`（12 行）+ `runtime/diagnostics.rs:575-593`（19 行）+ `virtual-router/lib.rs:741-760`（20 行）= **51 行删除**，替换为约 12 行调用样板 + 20 行算子本体 ≈ **净 -19 行**；更大的收益是**新增端点只改一处**，且 A/B/C 的行为分歧被消除
  - 可测试性：把现在 4 处各自 `#[cfg(test)]` 的字面量断言统一到一个算子的 contract test；**当前 A 与 B 的分歧没有任何测试覆盖**（否则不可能长期共存）
  - 可组合性：是 request/response/error 三张图之外最该被算子化的纯函数；`provider-multi-interface-wiring.graph.json` 已声明同类符号（`routecodex.v3.target.resolve_route_interface_scope`），合并后可直接 `impl Operator` 挂上
- **优先级**：**P0**
- **实施风险**：**低**。纯函数；三个注意点：① `console/impl_bulk.rs:1671` 的 `value => value` 兜底语义要保留（接受协议名原样返回）；② `virtual-router/lib.rs:759` 的 `value.trim_matches('/').replace('/', "_")` 兜底也要保留；③ **必须先决定「manifest 驱动 vs 硬编码」哪个是权威**——建议 manifest 优先、硬编码作 fallback（`matched_by` 字段显式暴露来源）

---

### XCUT-GAP-02：Gemini stream 后缀判定（**P1**）

- **当前实现路径**：
  - `server/endpoint_handlers.rs:139`：`|| (entry_protocol == "gemini" && path.ends_with(":streamGenerateContent"))`
  - `server/lib.rs:2032`：同上式
  - `server/executors.rs:849-851`：`path.split('?').next().unwrap_or(&path).ends_with(":streamGenerateContent")`（多了 `split('?')`，**与其他 6 处语义不一致**）
  - `runtime/hub_v1/skeleton/relay_runtime_core.rs:1082`：`C::ENTRY_PROTOCOL == V3HubEntryProtocol::Gemini && endpoint_path.ends_with(":streamGenerateContent")`
  - `runtime/hub_v1/codecs/gemini/gemini_relay_runtime.rs:1060`：字面量列举
  - `runtime/diagnostics.rs:584`、`virtual-router/lib.rs:747`、`config/types.rs:1189`：3 元后缀列表
- **重复证据（10 处生产实现）**：`grep -rn "streamGenerateContent" v3/crates/ --include=*.rs | grep -v tests.rs | grep -v "/tests/"` 命中 **13 行 / 10 文件**，其中 2 行是测试字符串（`kernel/v3_direct_gemini_codec.rs:409,436`），**11 行是生产代码**：
  1. `config/types.rs:1189` — 3 元后缀数组（权威通配辅助）
  2. `runtime/diagnostics.rs:584` — 3 元后缀数组（与 ① **完全同构**）
  3. `runtime/hub_v1/skeleton/relay_runtime_core.rs:1082` — `ends_with`，**不处理 query string**
  4. `runtime/hub_v1/codecs/gemini/gemini_relay_runtime.rs:1060` — 3 元后缀数组
  5. `runtime/hub_v1/codecs/gemini/gemini_relay_runtime.rs:495` — **URL 构造侧** `match stream_intent`
  6. `runtime/kernel/v3_direct_gemini_codec.rs:26` — `const GEMINI_STREAM_GENERATE_CONTENT`
  7. `runtime/kernel/v3_direct_gemini_codec.rs:356-361` — `gemini_endpoint_binding`：**唯一正确形态**（`split('?')` + 复用常量）
  8. `server/endpoint_handlers.rs:139` — `ends_with`，**不处理 query string**
  9. `server/lib.rs:2036` — `ends_with`，**不处理 query string**
  10. `server/executors.rs:850` — `split('?')` + `ends_with`
  11. `server/console/impl_bulk.rs:1670` — 字面路径 match

  **语义漂移已是既成事实**：③⑧⑨ 对 `":streamGenerateContent?alt=sse"` 返回 `false`，而 ⑦⑩ 返回 `true`；①②④⑪ 各自维护独立字面量表。**这是本片段发现的唯一一处「已有正确实现但未被复用」的横切重复**，比"完全没有正确实现"更容易修（把 ⑦ 提升为 pub 即可）。
- **建议算子名称**：`routecodex.v3.protocol.is_gemini_stream_suffix`
- **算子边界**：输入 `endpoint_path: &str`；输出 `bool`；副作用无；Whole
- **收益**：删除约 26 行重复（①②③④⑧⑨⑪ 七处判定体）；统一 query-string 处理语义（对齐 ⑦⑩）；`config/types.rs:1178` 的通配逻辑可复用此算子；`v3_direct_gemini_codec.rs:26` 的常量可直接下沉到 `routecodex-v3-config`
- **优先级**：**P1**
- **实施风险**：**低**。需先决定 query string 是否参与匹配（**建议参与**：Gemini SSE 客户端真实发 `?alt=sse`，③⑧⑨ 当前是**潜在 bug**）；改后应补一条 `":streamGenerateContent?alt=sse"` 的回归测试

---

### XCUT-GAP-03：OAuth refresh 状态机算子化（**P1**）

- **当前实现路径**（行号已复核）：
  - **状态**：`v3/crates/routecodex-v3-oauth/src/resolver.rs:14-20` `struct IdentityState { credential: Option<V3OAuthCredential>, rejected_refresh_failure: Option<(V3OAuthCredentialGeneration, Instant, V3OAuthError)> }`（**2 字段，其中一个是三元组缓存**）
  - **输出类型**：`:44` `pub struct V3OAuthResolution`
  - **注入点**：`:185` `pub trait V3OAuthRefreshClient: Send + Sync`（可 mock）
  - **转换入口**：`:221` `refresh_oauth_after_unauthorized_with_client` → `:232` `resolve_oauth<C>(declaration, rejected: Option<&V3OAuthCredentialGeneration>, client: &C) -> Result<V3OAuthResolution, V3OAuthError>`（**函数签名已经就是状态机的形状**：`rejected` 是输入状态，返回 `Resolution` 是输出状态）
  - **5 个状态转移（全部实证到行）**：
    1. `:255-257` `access_token().is_empty()` → `V3OAuthError::MissingCredential`
    2. `:261-264` `rejected.is_some_and(|r| r != &generation)` → 清空 `rejected_refresh_failure`，直接返回当前凭据（**拒绝代际已过期**）
    3. `:265-272` `rejected_refresh_failure` 命中且 `at.elapsed() < REJECTED_REFRESH_RETRY_DELAY` → 重放缓存错误（**重试窗口内短路**）
    4. `:273-281` `rejected.is_some() || needs_refresh(...)` → `refresh_credential` + `store_credential`
    5. `:287-291` 刷新失败且 `rejected.is_some()` → 写入 `rejected_refresh_failure = Some((generation, Instant::now(), error.clone()))`（**失败缓存**）
  - **并发保护（双重）**：`:244-245` 进程内 `identity_lock` + `:250-253` 跨进程 `StoreFileLock::acquire`（定义 `:117`）
  - **判定**：`:561-570` `needs_refresh(expires_at, refresh_before_seconds)`
  - **刷新**：`:572-628` `refresh_credential`
- **重复证据**：无重复（唯一实现）。**候选算子化的理由不是去重，而是该文件 1860 行已经是最复杂的横切状态机之一**，且 `provider_auth.rs:80-90` `resolve_provider_auth_with_client` 已在签名中携带 `rejected_generation: Option<&V3OAuthCredentialGeneration>` —— 这是状态机输入的形状，只是没有被显式建模为 Operator
- **建议算子名称**：`routecodex.v3.oauth.refresh_credential_generation`
- **算子边界**：
  - **输入**：`{ declaration: &V3OAuthDeclaration, rejected: Option<&V3OAuthCredentialGeneration>, refresh_client: impl V3OAuthRefreshClient }`
  - **输出**：`Result<V3OAuthResolution, V3OAuthError>`（`V3OAuthResolution` 已在 `:44-64` 定义）
  - **副作用**：磁盘 store 读写 + 跨进程文件锁 + 进程内 `identity_registry()` 状态
  - **Whole / Streaming**：Whole
- **收益**：
  - 去重行数：0 行（无重复）
  - 可测试性：当前 109 行内联 5 分支只能靠 `resolver.rs:704+` 的 `temp_dir` 端到端测试；算子化后可对 5 个状态分别注入假 `V3OAuthRefreshClient`
  - 可组合性：可挂入 `dags/` 新建 `v3.oauth_refresh_control.graph.json`，与 `active_key_selection_control` 同类
- **优先级**：**P1**
- **实施风险**：**中**。`resolver.rs` 已有清晰的 `V3OAuthResolution` 输出类型与 `V3OAuthRefreshClient` 注入点，但 file lock 与 in-process registry 的所有权需要保持不变；建议把现有 `resolve_oauth` 函数体搬进算子而不改锁语义

---

### XCUT-GAP-04：客户端响应快照捕获管道（**P1**）

- **当前实现路径**：
  - `v3/crates/routecodex-v3-server/src/live_snapshot.rs:640-687` `capture_v3_responses_relay_response`
  - `:688-795` `capture_v3_openai_chat_relay_response`（额外含 force_error_evidence 分支 `:695-731`）
  - `:951-993` `capture_v3_anthropic_relay_response`
  - `:994-1064` `capture_v3_gemini_relay_response`
  - `:1515-1560` `capture_v3_responses_direct_response`
  - `:114-145` `persist_v3_stream_observation_provider_response`（SSE 分支）
  - `v3/crates/routecodex-v3-server/src/live_snapshot_projections.rs:13-65` `capture_v3_foundation_runtime_response`
  - `v3/crates/routecodex-v3-server/src/executors.rs:212-235`（第 7 份直接内联在 openai_chat direct executor 里）
  - `v3/crates/routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs:349, 420-447`（第 8 份：Direct dry-run 投影）
- **重复证据（7-8 处）**：
  - `grep -rn '"object": "routecodex.v3.client_response_snapshot"' v3/crates/ --include=*.rs | grep -v tests` = **7 处**：`live_snapshot.rs:154, 750, 964, 1012, 1530`、`executors.rs:212`、`kernel/direct_protocol_plan.rs:433`
  - `grep -rn "persist_v3_codex_sample_payload(" v3/crates/ --include=*.rs | grep -v tests | wc -l` = **18 处调用**（定义 1 处 + 调用 17 处）
  - `grep -rn "capture_raw_response(" v3/crates/ --include=*.rs | grep -v tests` = **4 处调用**（`direct_protocol_plan.rs:349`、`live_snapshot_projections.rs:47`、`live_snapshot.rs:659` + 定义 `debug/lib.rs:393`）
  - 每处 30-60 行内，差异仅：`source` 字符串（`"live_server_openai_chat_response"` / `"live_server_anthropic_relay_response"` / `"live_server_gemini_response"` / `"live_server_direct_response"` / `"live_server_direct_response_bytes"` / `"live_server_responses_relay_response"`）与 `bodyKind`（`"json"` / `"sse"` / `"bytes"`）；`node_trace` / `error_chain` / `observability` / `persist_v3_codex_sample_payload(state, entry_protocol, endpoint, request_id, "response.json", &payload)` 调用样板**完全一致**
- **建议算子名称**：`routecodex.v3.observability.capture_client_response_snapshot`
- **算子边界**：
  - **输入**：`{ state: &V3ListenerState, trace_scope: &V3DebugTraceScope, entry_protocol: &str, endpoint: &str, request_id: &str, source: &'static str, body: ClientResponseBody, status: u16, node_trace: Vec<&'static str>, error_chain: Vec<&'static str>, observability: Option<&V3RuntimeObservability> }`
  - **输出**：`Option<Response<Body>>`（错误响应，成功返回 None）
  - **副作用**：`persist_v3_codex_sample_payload`（磁盘写）+ `debug.capture_raw_response`（debug runtime 写）
  - **Whole / Streaming**：SSE 分支走 Streaming（`persist_v3_stream_observation_provider_response` 已是流式聚合）
- **收益**：
  - 去重行数算式：7 处 × 约 25 行 json! 样板 = **175 行**；统一到 1 个算子（约 60 行）+ 7 处调用样板（每处 8 行 × 7 = 56 行）= 净 **-60 行**；再叠加 18 处 `persist_v3_codex_sample_payload` 调用样板（每处约 8 行 if let Err 包装）≈ **再减 100 行**
  - 可测试性：`"object": "routecodex.v3.client_response_snapshot"` 的字段形状当前只能在 6 个协议各自的端到端测试里间接验证；算子化后可以单测 1 次
  - 可组合性：与 `docs/architecture/dagpipe/graphs/v3.provider_usage_persistence.graph.json` 声明的 observability operator 族形成上下游
- **优先级**：**P1**
- **实施风险**：**中**。6 个 `capture_*` 函数各自被对应协议 executor 调用，参数类型 `V3ResponsesRelayRuntimeOutput` / `V3OpenAiChatRelayRuntimeOutput` / `V3AnthropicRelayRuntimeOutput` / `V3GeminiRelayRuntimeOutput` / `V3Server16HttpFrame` / `V3FoundationRuntimeOutput` **各不相同**，需要先抽 `ClientResponseBody` 枚举（`kernel/direct_protocol_plan.rs:410-429` 已有一个 `V3ClientBody` 形状可参考）。建议先在 server 侧统一，再下沉 runtime

---

### XCUT-GAP-05：Request ID 分配样板（**P2**）

- **当前实现路径**：
  - `server/request_identity.rs:3-53`：`allocate_v3_console_request_id` / `allocate_v3_console_request_identity` / `next_v3_console_request_identity`
  - 调用样板 10 处：`server/lib.rs:1882, 1906, 1924, 1944`、`server/websocket.rs:34, 58, 76, 91`、`server/frames/http_json.rs:433, 458`，外加 `endpoint_handlers.rs:72` 走 `allocate_v3_console_request_identity`
- **重复证据（11 处）**：每处形态完全一致：
  ```rust
  let request_id = match allocate_v3_console_request_id(&state, &path, None) {
      Ok(request_id) => request_id,
      Err(response) => return *response,
  };
  ```
  `grep -n "match allocate_v3_console_request_id" v3/crates/routecodex-v3-server/src --include=*.rs | grep -v tests` = 10 行
- **建议算子名称**：不必新建算子，**合并为单一 helper**：`fn with_v3_console_request_id<T>(state, path, payload, f: impl FnOnce(&V3AllocatedRequestIdentity) -> Response<Body>) -> Response<Body>`
- **算子边界**：输入 `(state, path, payload, continuation)`；输出 `Response<Body>`；副作用：`state.request_counter` 互斥锁 + 磁盘持久化（`request_id.rs:32+`）
- **收益**：11 处 × 4 行 = 44 行样板 → 11 处 × 1 行 = 11 行 + 1 处 8 行 helper ≈ **净 -25 行**；更重要的是把「request-id 分配失败 → 598 响应」这一错误路径单点化
- **优先级**：**P2**
- **实施风险**：**低**。但 `websocket.rs` 4 处硬编码 `"/v1/responses"`，需要先抽成参数才能复用 helper

---

### XCUT-GAP-06：Provider action gate 状态机（**P2**）

- **当前实现路径**：
  - `v3/crates/routecodex-v3-runtime/src/provider_action_gate.rs:40-72` `V3ProviderActionProviderScope`（`server_id`/`routing_group`/`session_id`/`provider_runtime_identity`）
  - `:72-140` `V3ProviderActionGateKey { provider_scope, session_id, normalized_error_family }`（`PartialEq` 忽略 `session_id`，`:126-131`）
  - `:141-146` `V3ProviderActionGateMode { Isolated, Medium, Sustained }`
  - `:220-247` `V3ProviderActionGateState`（8 字段：`generation`/`mode`/`consecutive_failures`/`minimum_delay_ms`/`next_admission_at`/`success_transition_generation`/`terminal_transition_generation`/`waiter_queue`）
  - `:570-620` `record_failure_with_minimum_delay_locked`（mode 跃迁：1→Isolated / 2→Medium / ≥3→Sustained）
  - `:359-536` `record_success`（成功跃迁 4 分支）
  - `:903-911` `mode_delay_ms`（1000/3000/5000 ms 阶梯）
- **重复证据**：**无重复**（唯一状态机实现，`provider_action_gate.rs` 共 1115 行）。**但它不是孤立的** —— 生产链路实证：
  ```
  gemini_relay_runtime.rs:819 / openai_chat_relay_runtime.rs:621   ← 生产入口（SSE post-commit 失败）
    → provider_failure_runtime_policy_health.rs:950 record_post_commit_provider_stream_failure_from_source_for_interface
      → :996 record_provider_action_failure_in_scope_for_interface
        → :844 record_provider_action_failure_in_scope_with_minimum_delay_for_interface
          → :854 self.action_gate.record_failure_with_minimum_delay(...)   ← 真状态机写入
  ```
  成功侧：`provider_failure_runtime_policy_health.rs:802 self.action_gate.record_provider_success(&provider_scope)`（上游 `:717/:738/:753` 的 `record_provider_success_in_failure_scope*` 方法族）。
  **注意**：直接 `grep "record_failure_and_wait"` 在生产代码里 0 命中是**误导性的**——那是 `provider_action_gate.rs` 自己的公共方法，生产路径走的是 `record_failure_with_minimum_delay`（同步版）而非 `record_failure_and_wait`（异步等待版）。**两个方法都是真实现，但只有同步版被生产使用**；异步等待版 `record_failure_and_wait` 仅被 `tests/provider_action_gate_contract.rs:73,320,325` 使用。这本身是一个值得记录的**「双 API 只用一个」**问题（P5-WS2 遗留）
- **建议算子名称**：`routecodex.v3.provider_action.admission_gate`
- **算子边界**：
  - **输入**：`{ key: V3ProviderActionGateKey, configured_minimum_delay_ms: u64, action: RecordFailure | RecordSuccess | Acquire }`
  - **输出**：`V3ProviderActionAdmission { admitted: bool, wait_ms: u64, mode: V3ProviderActionGateMode }`（`:148-165`）
  - **副作用**：进程内 `HashMap<V3ProviderActionGateKey, V3ProviderActionGateState>` + `watch::Sender` 通知 waiter
  - **Whole**：Whole
- **收益**：
  - 去重行数：0
  - **可观测性**：算子化后可以挂进 `dags/` 作为一张 `v3.provider_action_admission.graph.json`，让 1115 行状态机对外可见；当前它在文件内部，审计工具只能靠 `grep` 找
  - 可组合性：算子化后可直接被 `provider_failure_runtime_policy.rs` 与未来的 rate-limit 控制面共同消费
- **优先级**：**P2**
- **实施风险**：**中**。**有生产消费者**（`gemini_relay_runtime.rs:819` / `openai_chat_relay_runtime.rs:621` 的 SSE post-commit 失败路径），不是纯测试代码；改动需覆盖 SSE 收尾回归。另需决定 `record_failure_and_wait`（异步等待版，仅测试使用）是接线还是删除

---

### XCUT-GAP-07：Provider probe lifecycle 调度器（**P2**）

- **当前实现路径**：
  - `v3/crates/routecodex-v3-runtime/src/provider_probe_lifecycle.rs:167-207` `V3ManagedProbeSender` + `V3ProviderDiagnosticOutcome` + `V3DiagnosticOwnership` + `V3ProbeInitiation`（5 状态 enum）
  - `:314-377` `aggregate_provider_probe_scheduler`（后台 owner 注册）
  - `:379-412` `managed_probe`（生成器）
  - `:411-475` `initiate_cooldown_rescue_probe`（**`#[cfg(test)]`**）
  - 底层状态：`provider-responses/provider_cooldown_probe.rs:22-60` `V3ProviderCooldownProbeState`（5 字段：`blocked_until_ms`/`next_probe_at_ms`/`probe_interval_ms`/`long_probe_backoff`/`rescue_probe_attempted`）
  - 底层 API：`provider-responses/health.rs:1213-1483` `acquire_provider_cooldown_rescue_probe*` / `complete_provider_cooldown_probe_success*_with_permit` / `complete_provider_cooldown_probe_failure_with_permit`
- **重复证据**：**无重复**。但 `provider_cooldown_rescue.rs`（146 行全 `#[cfg(test)]`）与 `provider_probe_lifecycle.rs:411-475` 的 `initiate_cooldown_rescue_probe`（也是 `#[cfg(test)]`）**两份测试代码做了同一件事**（批量 rescue probe 触发），生产里只有 `provider_probe_lifecycle.rs:314-412` 的调度器。`grep -rn "run_exhaustion_rescue_probes\|initiate_cooldown_rescue_probe" v3/crates/ --include=*.rs | grep -v "/tests/" | grep -v "lifecycle.rs\|rescue.rs"` = 0 命中生产调用
- **建议算子名称**：`routecodex.v3.provider.probe_schedule_tick`
- **算子边界**：
  - **输入**：`{ manifest: &V3Config05ManifestPublished, shutdown: watch::Receiver, candidates_due: impl Iterator<Item=V3ProviderCooldownProbeKey> }`
  - **输出**：`V3ProviderDiagnosticOutcome`（`:176-184`）
  - **副作用**：`V3ProviderHealthStore` 状态写 + 后台 tokio 任务 spawn
  - **Whole**：每次 tick 一个 Whole 单元
- **收益**：去重 0 行；**消除两份测试代码的不一致**（`rescue.rs` 批量版 vs `lifecycle.rs:411` 单点版）；让 cooldown→probe 触发判定从「grep 才能找到」变成图节点
- **优先级**：**P2**
- **实施风险**：**中**。后台任务与 `probe_owner` 所有权需要保持原样

---

### XCUT-GAP-08：Active-key 队列选择算子（**P1**）

- **当前实现路径**（行号已复核）：
  - `v3/crates/routecodex-v3-target/src/active_keys.rs:121-126` `V3ActiveKeySelectionState { store: Mutex<Store>, persistence: Mutex<()>, path: Option<PathBuf> }`
  - `:128-135` `Store { pools: BTreeMap<V3ActiveKeyScope, Pool>, provider_accounts: BTreeMap<String, ProviderAccount>, retained: BTreeSet<V3ActiveKeyIdentity>, tick: u64, persistence_error: Option<String> }`
  - `:230-236` `Pool { .., held: BTreeSet<V3ActiveKeyIdentity>, transitions: BTreeMap<V3ActiveKeyIdentity, u64>, .. }`
  - `:275` `from_file`（持久化 `Persisted { holds: Vec<PersistedPool> }`）
  - `:571` `release` / `:597` `snapshot` —— **两个公共动作入口**
  - `:137-` `configure_provider_accounts` / `preview_provider_accounts` / `begin_provider_account_dispatch` / `advance_provider_account_after_failure`
  - Provider account rotation：`target/account_rotation.rs`（`ProviderAccount::new` / `preview` / `begin` / `fail`）
  - **已登记**：`docs/architecture/dags/v3.active_key_selection_control.graph.json:45` 把 `routecodex.v3.target.V3ActiveKeySelectionState` 登记为节点，`:53` 的 `notes` 明确写 `V3ActiveKeySelectionState::snapshot (GET) / ::release (POST)` 是其动作
- **重复证据**：无重复。但 `error/active_keys.rs:86-160` 的 `classify_v3_active_key_failure` / `plan_v3_active_key_recovery` 是**另一个相关但不同的决策器**（请求级 failure class），与 `target/active_keys.rs` 的持久化队列**没有共享类型**，调用点分散在 4 个协议 relay runtime（`gemini_relay_runtime.rs:241`、`responses_relay_runtime.rs:63`、`anthropic_relay_runtime.rs:386`、`openai_chat_relay_runtime.rs:285`，每个都接受 `Option<Arc<V3ActiveKeySelectionState>>`）
- **建议算子名称**：`routecodex.v3.target.active_key_state_transition`（把现有登记的 `routecodex.v3.target.V3ActiveKeySelectionState` 改名为动作名而非类型名）
- **算子边界**：
  - **输入**：`{ scope: V3ActiveKeyScope, action: Snapshot | Release(member), command_envelope: V3ServerActiveKeyLocalControlCommand }`
  - **输出**：`Result<V3ActiveKeyControlResult, V3ActiveKeyStateError>`（`UnknownScope` / `UnknownMember` / `InvalidStrategy` / `Persistence(String)`）
  - **副作用**：`store: Mutex<Store>` + `path: Option<PathBuf>` 持久化
  - **Whole**：Whole
- **收益**：
  - 去重行数：0
  - **治理闭环**：当前 `dags/v3.active_key_selection_control.graph.json` 已登记节点 + resource map，但**没有 `impl Operator`** —— 治理绿灯掩盖了「图里写了但代码里没实现」的落差；算子化后图-代码双向可验证
  - 可测试性：`Store::default()` + `from_file` 已能单独构造；算子化后可加 5 个状态转换的表驱动测试
- **优先级**：**P1**
- **实施风险**：**低**。已有 `snapshot` / `release` 两个公共入口，签名清晰

---

### XCUT-GAP-09：Provider secret 解析的 provider-type dispatch（**P3**）

- **当前实现路径**：
  - 业务侧：`provider-responses/transport/request_metadata.rs:14-25` `V3ProviderHttpAuthCarrier { ExistingBearer, GeminiApiKey }` + `V3Transport13ResponsesRequest::with_gemini_auth_kind`
  - 业务侧 Anthropic 特例：`transport.rs:517-532` `apply_anthropic_messages_compat_headers`（内联 `if !has_header("x-api-key") { header("x-api-key", secret) }`）
  - 业务侧通用 dispatch：`transport.rs:1325-1345`（`ExistingBearer => request.bearer_auth(secret)`，GeminiApiKey 走另一分支）
  - Discovery 侧又一遍：`transport.rs:2297-2309` `match provider_type { "anthropic" => x-api-key, "gemini" => x-goog-api-key, _ => bearer_auth }`
- **重复证据（2 处）**：`transport.rs:2297-2309`（3 分支 match）与 `request_metadata.rs:15-25`（2 值 enum）+ `transport.rs:1325-1345`（enum dispatch）**做同一件事**，但 discovery 侧用 `provider_type: &str` 字符串匹配，业务侧用 `V3ProviderAuthType` enum。`grep -n "x-goog-api-key" v3/crates/ --include=*.rs | grep -v tests` = 3 处（`transport.rs:2297`、`admin/provider_probe.rs:713`、`transport/...tests.rs`）
- **建议算子名称**：`routecodex.v3.provider_auth.apply_auth_carrier`（把 discovery 侧 `provider_type: &str` 提升为 `V3ProviderAuthType`，复用同一 enum）
- **算子边界**：输入 `(request: reqwest::RequestBuilder, secret: &V3ResolvedProviderAuth, carrier: V3ProviderHttpAuthCarrier, provider_headers: &[V3ProviderRequestHeader])`；输出 `reqwest::RequestBuilder`；副作用无
- **收益**：删除 `transport.rs:2297-2309` 13 行；discovery 侧改用 enum 后，`admin/provider_probe.rs:713` 的 scrub 列表（`"authorization" | "x-api-key" | "api_key" | "apikey" | "x-goog-api-key" | "cookie"`）也能跟着收敛
- **优先级**：**P3**
- **实施风险**：**低**。但 discovery 是 WebUI onboarding 路径，需要单独跑 `admin` crate 的测试

---

### XCUT-GAP-10：endpoint_trace 中的 handoff 合并 2 写（**P3**）

- **当前实现路径**：
  - `v3/crates/routecodex-v3-server/src/endpoint_trace.rs:73-85` `merge_v3_direct_handoff_provider_failure_events(output: &mut V3ResponsesRelayRuntimeOutput, direct_events: Vec<V3RuntimeProviderFailureObservation>)`
  - `:86-97` `merge_v3_relay_handoff_provider_failure_events_into_direct_frame(frame: &mut V3Server16HttpFrame, relay_events: Vec<V3RuntimeProviderFailureObservation>)`
- **重复证据（2 处）**：两个函数体 except 参数类型完全一致（`observability.get_or_insert_with(Default::default())` → `merged.append(&mut observability.provider_failure_events)` → 赋回）。调用点 4 处：`endpoint_handlers.rs:1005-1006`、`lib.rs:32-33`、`responses_direct_server_outcome.rs:28, 32, 447`
- **建议算子名称**：不必新建，**抽 trait** `trait V3HasProviderFailureEvents { fn events_mut(&mut self) -> &mut Vec<V3RuntimeProviderFailureObservation>; }`，一个 `merge_v3_provider_failure_events` 取代两个
- **收益**：删除 25 行 → 12 行；调用方类型推断不变
- **优先级**：**P3**
- **实施风险**：**低**

---

### XCUT-GAP-11：Console entry-protocol label 与权威映射合并（**并入 XCUT-GAP-01**）

- 已合并进 XCUT-GAP-01。单独列出是因为 `console/impl_bulk.rs:1665-1678` 有一个**额外语义**：接受 `"anthropic"` / `"gemini"` 等已是协议名的字符串原样返回（`value => value` 兜底），而 `config/types.rs:1018` 不接受协议名作为端点。合并时需要保留 `format_v3_console_safe_label` 的兜底

---

### XCUT-GAP-12：Provider usage persistence / closeout / query 算子化（**P2**）

- **当前实现路径**：
  - 持久化 store：`v3/crates/routecodex-v3-debug/src/observability_store.rs:287-1338` `V3ProviderUsagePersistenceStore`（7 公共方法）
  - server 侧调度：`v3/crates/routecodex-v3-server/src/webui_observability/persistence.rs:512-601` `run_v3_webui_observability_persistence_writer`（后台 writer 主循环）+ `:580` `close_generation()` + `:602-627` `persist_queue_gaps` + `:1069` `persist_row_before_detail`
  - 查询聚合：`v3/crates/routecodex-v3-admin/src/api/observability/provider_usage.rs:42-500` `ProviderUsageQuery`（`from_params` / `resolve_range`）+ `:254-403` `UsageAccumulator`（`add_request` / `add_success` / `add_attempt` / `add_usage` / `finish`）+ `:493-599` `ProviderUsageSourceFilters::matches`
  - **3 张已登记图**：`graphs/v3.provider_usage_persistence.graph.json`（4 节点）/ `v3.provider_usage_persistence_closeout.graph.json`（6 节点）/ `v3.provider_usage_query.graph.json`（4 节点），共 **14 个 operator 名**
- **重复证据**：14 个 operator 名全部 `grep -rn ... v3/crates/ --include=*.rs` **0 命中**（命令与输出见 D.4）；真实实现是 4 个大函数：`observability_store.rs::append_fact` / `persistence.rs::run_v3_webui_observability_persistence_writer` / `persistence.rs::persist_queue_gaps` / `admin/...provider_usage.rs::ProviderUsageQuery::from_params` + `UsageAccumulator::finish`
- **建议算子名称**：**按图声明逐个实现**（14 个），但优先级分两档：
  - 先做 4 个核心：`resolve_provider_usage_work` / `persist_provider_usage_facts` / `close_provider_usage_writer` / `resolve_provider_usage_query`
  - 后做 10 个包装（`report_*` / `retain_*` / `close_*`）
- **算子边界**：输入输出均已在 `graphs/v3.provider_usage_*.graph.json` 的 `inputs` / `output` / `arc_id` 字段里声明（`"用量持久化工作项"` → `"统计事实与原始明细或识别失败"` → ...）；副作用为磁盘 JSONL 写
- **收益**：
  - 去重行数：0（当前唯一实现）
  - **治理闭环**：3 张图 + resource map 已写好读写契约，仅缺 Rust 侧挂接；算子化后 `dagpipe graph validate` 的「operator bindings are syntactically present」升级为「operator impl exists」
  - 可测试性：`observability_store.rs:287+` 已有 `open_with_limits` 注入，算子化后可表驱动测试 6 种边界（`容量拒收` / `写入失败` / `未变` / `已落盘` / `tail 修复` / `generation 异常计数`）
- **优先级**：**P2**
- **实施风险**：**中**。14 个算子需要与现有 `V3ProviderUsagePersistenceStore` 方法签名逐一映射，不能改变磁盘格式

---

## C. 9 张既有 graph.json 的实现真伪判定表

> 判定三态：
> - **已实现**：operator 名在 v3/crates/ 里被真正注册为 Operator —— 满足任一：① `impl Operator for` 手写实现；② `define_graph_callback_operator!` 调用点（宏体在 `operation_runner/mod.rs:51` 生成 `impl<F> pipeline_runtime::Operator`）；③ 该名同时出现在 `precompiled.rs:22-42` 的 `OPERATOR_NAMES` 白名单。
> - **裸函数路径伪装**：operator 末段符号在 v3/crates/ 里存在，但只是普通函数 / 方法 / `Drop` impl，**未实现 `Operator` trait、也不在 `OPERATOR_NAMES` 白名单**。
> - **仅登记未实现**：operator 名（或末段符号）在 v3/crates/ 里 `grep -rn` 0 命中。

> ⚠ **不适用于本节的判据**：`grep -rn "impl Operator for" v3/crates/ | wc -l` 只返回 4（`capture_client_json.rs:13`、`project_standard_provider_request.rs:50`、`precompiled.rs:121`、`precompiled.rs:369`）。**`err01..err06` 与全部 response 算子都不在这个列表里** —— 它们是宏生成的（见方法学更正 C.0）。据此判定「err 链 6/6 未实现」是错的；本表给出的是逐符号实证结果。

| # | 图 | 节点数 | 声明的 operator 名 | 判定 | 证据 |
|---|---|---|---|---|---|
| 1 | `graphs/provider-cooldown-recovery.graph.json` | 9 | `routecodex.v3.provider.evaluate_business_recovery_eligibility` / `acquire_selected_business_recovery_trial` / `select_declared_successor_after_trial_unavailable` / `execute_owned_business_attempt` / `settle_owned_business_recovery_success` / `defer_owned_business_recovery_with_successor` / `release_terminal_or_cancelled_business_recovery` / `ignore_superseded_business_recovery_outcome` / `publish_business_recovery_disposition` | **仅登记未实现（9/9）** | `grep -rn "evaluate_business_recovery_eligibility\|acquire_selected_business_recovery_trial\|select_declared_successor_after_trial_unavailable\|execute_owned_business_attempt\|settle_owned_business_recovery_success\|defer_owned_business_recovery_with_successor\|release_terminal_or_cancelled_business_recovery\|ignore_superseded_business_recovery_outcome\|publish_business_recovery_disposition" v3/crates/ --include=*.rs` = **每项 0 命中**。底层能力存在但名字对不上：`provider-responses/health/probe_schedule.rs:17` `acquire_provider_business_recovery_trial_for_interface`、`runtime/execution_control.rs:345` `acquire_business_recovery_trial_with_options`、`:386` `settle_business_recovery_success`、`:407` `settle_business_recovery_failure` |
| 2 | `graphs/provider-listener-health.graph.json` | 3 | `routecodex.v3.runtime.construct_listener_health` / `routecodex.v3.server.bind_listener_and_recovery_owner` / `routecodex.v3.server.publish_aggregate_custody` | **仅登记未实现（3/3）** | `grep -rn "construct_listener_health\|bind_listener_and_recovery_owner\|publish_aggregate_custody" v3/crates/ --include=*.rs` = **3 项全 0 命中**。底层能力存在但名字对不上：`server/listener_accept.rs`、`server/aggregate_probe_lifecycle.rs:306` `join`、`server/restart_closeout.rs` |
| 3 | `graphs/provider-multi-interface-wiring.graph.json` | 7 | `routecodex.v3.config.parse_v3_config_02_authoring` / `validate_v3_config_03_schema_from_v3_config_02` / `build_v3_config_04_resource_registry_from_v3_config_03` / `publish_v3_config_05_manifest_from_v3_config_04` / `routecodex.v3.target.resolve_route_interface_scope` / `routecodex.v3.target.expand_candidates` / `routecodex.v3.target.select_available` | **裸函数路径伪装（7/7）** | 4 个 config 算子有真实函数：`config/lib.rs:83, 87, 93, 99`。`expand_candidates` 存在为 `target/lib.rs:606` `V3TargetInterpreter::expand_candidates`（方法，非 Operator）。`select_available` 存在为 `target/lib.rs:956/974/992` `select_available_with_health*`（方法）。**`resolve_route_interface_scope` 0 命中**（`grep -rn "fn resolve_route_interface_scope" v3/crates/` = 0）。**全部未 `impl Operator`** |
| 4 | `graphs/responses-namespace-shell-roundtrip.graph.json` | 13 | `routecodex.v3.server.receive_responses_request` / `routecodex.v3.inbound.normalize_request_losslessly` / `routecodex.v3.operation.bind_namespace_declarations` / `routecodex.v3.provider.complete_first_attempt` / `routecodex.v3.response.restore_declared_tool_identity` / `routecodex.v3.server.write_client_frame` / `test.consumer.execute_declared_shell_tool` / `test.consumer.read_shell_marker` / `routecodex.v3.server.receive_paired_followup` / `routecodex.v3.operation.bind_responses_history_identity` / `routecodex.v3.provider.complete_followup_attempt` / `routecodex.v3.server.write_client_frame`（复用）/ `routecodex.v3.runtime.finalize_successful_roundtrip` | **0/13 真 Operator；2/13 裸函数伪装（同名不同义）；11/13 仅登记未实现** | **本行是本次复核的更正项**（原稿写作「2/13 已实现」，与基线 §3.1 判定冲突，且与本表 C.1 汇总不自洽）。逐项复核：<br>• `routecodex.v3.inbound.normalize_request_losslessly`：`grep -rn "normalize_request_losslessly" v3/crates/ --include=*.rs` 仅 **4 行，全部是字符串字面量** —— `operation_runner/precompiled.rs:39`（`OPERATOR_NAMES` 常量，且名字是 `routecodex.v3.operation.` 而非 `routecodex.v3.inbound.`）、`operation_runner/tests.rs:483`（测试 fixture）、`hub_v1/req_inbound_02_normalized.rs:76`（错误消息 `"...canonical execution failed..."`）、`hub_v1/req_inbound_02_normalized_tests.rs:516`（测试断言）。**无 `impl Operator`、无 `define_graph_callback_operator!`、不在本图 namespace 的白名单内** → **仅登记未实现**，且与 request 图同名节点**namespace 不一致**（`routecodex.v3.inbound.` vs `routecodex.v3.operation.`）<br>• 其余 12 个节点中，`grep -rn "bind_namespace_declarations\|bind_responses_history_identity\|complete_first_attempt\|complete_followup_attempt\|restore_declared_tool_identity\|receive_responses_request\|receive_paired_followup\|finalize_successful_roundtrip" v3/crates/ --include=*.rs` = **8 项全 0 命中** → 仅登记未实现（8 个）<br>• `test.consumer.*` 两项 0 命中，图注声明为**外部测试 contract**（刻意不实现）→ 计入「仅登记未实现」但应标注为**设计意图**<br>• `routecodex.v3.server.write_client_frame`（两节点复用）：仅命中 `routecodex-v3-hooks/src/appserver.rs:820` 的 `fn write_client_frame(&mut stream, opcode, payload)` —— 那是 **WebSocket 控制帧写函数**，与「HTTP 客户端响应帧提交」**同名不同义** → 计入**裸函数伪装（伪命中）**。<br>合计：**0 真 Operator + 2 伪命中 + 11 仅登记未实现 = 13** |
| 5 | `graphs/responses-sse-client-frame-commit.graph.json`（SSE worker 主责） | 10 | `routecodex.v3.runtime.collect_direct_sse_attempt_after_terminal_with_hooks` / `routecodex.v3.runtime.V3CommittedClientSseBuilder::seal_after_validated_terminal` / `routecodex.v3.error.err01..err05`（5 个）/ `routecodex.v3.server.V3ClientDisconnectSlot::record_disconnect` / `routecodex.v3.server.V3ClientSseChannelStream::drop` / `routecodex.v3.runtime.V3AttemptReservation::drop` | **0/10 真 `impl Operator`；5/10 = 裸函数（err01..err05，已注册白名单）；5/10 = 裸函数伪装** | **本行是本次复核的更正项**（原稿把 err01..err05 判为 `impl Operator`，把两个 `::drop` 判为已实现，均为假阳性）。逐个实证：<br>• `err01..err05`：`operation_runner/operators/err0N_*.rs` 内**无 `impl Operator`、无 `pipeline_runtime` 引用**（`grep -n "impl Operator\|pipeline_runtime" .../err0*.rs | wc -l` = **0**），只有 `pub(crate) fn run_v3_err0N_*_operator(...) -> Result<(Value, Typed), OperationRunnerError>` 普通函数。它们**在 `OPERATOR_NAMES` 白名单内**（`precompiled.rs:23-27`），但**从未被实现为 trait**、**无 error 整图执行入口**（`precompiled.rs` 只有 `run_precompiled_request_graph:483` / `run_precompiled_response_graph:527`，**无 error 版**）。判定：**裸函数（白名单内，接线方式为直接 fn 调用）**<br>• `collect_direct_sse_attempt_after_terminal_with_hooks` → `kernel.rs:45` re-export + `kernel/direct_runtime_helpers_stream.rs` 普通函数（**非 Operator**）<br>• `seal_after_validated_terminal` → `execution_control.rs:1140` `pub(crate) fn`（**非 Operator**）<br>• `record_disconnect` → `server/client_sse_transport.rs:103` trait 方法（**非 Operator**）<br>• `V3ClientSseChannelStream::drop` → `client_sse_transport.rs:457-462`（**非 Operator**）<br>• `V3AttemptReservation::drop` → `execution_control.rs:797` `Drop` impl（**非 Operator**）<br>**判定：0/10 真 Operator trait 实现；10/10 均为裸函数/方法/Drop。SSE 片段由 SSE worker 主责，此处只做存在性判定。** |
| 6 | `graphs/v3.provider_usage_persistence.graph.json` | 4 | `routecodex.v3.observability.resolve_provider_usage_work` / `persist_provider_usage_facts` / `retain_provider_usage_detail` / `report_provider_usage_persistence` | **仅登记未实现（4/4）** | `grep -rn "resolve_provider_usage_work\|persist_provider_usage_facts\|retain_provider_usage_detail\|report_provider_usage_persistence" v3/crates/ --include=*.rs` = **4 项全 0 命中**。真实实现见 XCUT-GAP-12 |
| 7 | `graphs/v3.provider_usage_persistence_closeout.graph.json` | 6 | `routecodex.v3.observability.close_provider_usage_writer` / `resolve_provider_usage_work`（复用）/ `persist_provider_usage_closeout_state` / `close_provider_usage_generation` / `join_provider_usage_writer` / `report_provider_usage_closeout` | **仅登记未实现（6/6）** | `grep -rn "close_provider_usage_writer\|persist_provider_usage_closeout_state\|close_provider_usage_generation\|join_provider_usage_writer\|report_provider_usage_closeout" v3/crates/ --include=*.rs` = **5 项全 0 命中**（加上复用的 `resolve_provider_usage_work` 共 6 节点全未实现） |
| 8 | `graphs/v3.provider_usage_query.graph.json` | 4 | `routecodex.v3.admin.resolve_provider_usage_query` / `read_provider_usage_source` / `aggregate_provider_usage` / `respond_provider_usage_query` | **仅登记未实现（4/4）** | `grep -rn "resolve_provider_usage_query\|read_provider_usage_source\|aggregate_provider_usage\|respond_provider_usage_query" v3/crates/ --include=*.rs` = **4 项全 0 命中**。真实实现见 XCUT-GAP-12 |
| 9 | `dsh-responses-function-call-terminal.graph.json` | 3 | `routecodex.v3.operation.govern_chat_response` / `routecodex.v3.operation.project_completed_function_call_response` / `routecodex.v3.operation.frame_committed_client_response` | **2/3 已实现，1/3 仅登记未实现** | `govern_chat_response`：`hub_v1/resp_chat_process_03_governed.rs:22` `define_graph_callback_operator!(GovernChatResponseGraphOperator, "routecodex.v3.operation.govern_chat_response")` ✓（真实注册进 `OPERATOR_NAMES`）。`frame_committed_client_response`：`hub_v1/server_resp_outbound_06_client_frame.rs:9` `define_graph_callback_operator!(FrameCommittedClientResponseJsonOperator, OPERATOR_NAME)` ✓。`project_completed_function_call_response`：`grep -rn "project_completed_function_call_response" v3/crates/ --include=*.rs` = **0 命中**，且**不在 `precompiled.rs:22-42` 的 `OPERATOR_NAMES` 20 项白名单内** → 即便将来实现也会被 `operator_name()` 直接拒绝（`precompiled.rs:453-462`）。判定：**仅登记未实现** |

### C.0 判定方法学更正（⚠ 必读，含对基线报告的更正项）

本片段在判定过程中发现**两类系统性假阳性**，并顺带发现**基线报告对错误链的判定本身值得复核**。一并记录如下。

#### C.0.1 `impl Operator` 字面量 grep 不是充分判据

全仓 `grep -rn "impl Operator for" v3/crates/` 只命中 4 处：`capture_client_json.rs:13`、`project_standard_provider_request.rs:50`、`precompiled.rs:121`（`ScopedOperatorSlot`）、`precompiled.rs:369`（`ArcOperator`）。但**响应链 5 个算子都是宏生成的**：

```bash
$ grep -n -A 3 "define_graph_callback_operator!" \
    v3/crates/routecodex-v3-runtime/src/operation_runner/provider_request.rs \
    v3/crates/routecodex-v3-runtime/src/hub_v1/resp_*.rs \
    v3/crates/routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs
# operation_runner/provider_request.rs:6, 10, 14 (3 个 request 算子)
# hub_v1/provider_resp_compat_02_provider_compat.rs:15 (AdjustProviderPrivateResponseGraphOperator)
# hub_v1/resp_inbound_02_normalized.rs:13 (NormalizeProviderResponseGraphOperator)
# hub_v1/resp_outbound_05_client_semantic.rs:8 (InverseProjectClientResponseOperator)
# hub_v1/resp_chat_process_03_governed.rs:22 (GovernChatResponseGraphOperator)
# hub_v1/server_resp_outbound_06_client_frame.rs:9 (FrameCommittedClientResponseJsonOperator)
```

宏体 `operation_runner/mod.rs:37-90` 生成 `impl<F> pipeline_runtime::Operator for $name<F>` —— **`grep "impl Operator for"` 永远搜不到这些**。正确判据是三者取并集：`impl Operator for` ∪ `define_graph_callback_operator!` 调用点 ∪ 该名是否在 `OPERATOR_NAMES` 白名单。

#### C.0.2 末段符号宽松匹配会产生海量假阳性

`grep <lastSegment>` 会在 `drop` / `parse` / `write_client_frame` 等高频词上爆掉。本片段的 `V3ClientSseChannelStream::drop`（loose=1802 行）与 `V3AttemptReservation::drop`（loose=1802 行）都是这类假阳性；`responses-namespace-shell-roundtrip` 的 `write_client_frame` 命中的是 `routecodex-v3-hooks/src/appserver.rs:820`（WebSocket 控制帧写），与图语义无关。

#### C.0.3 ⚠ **对基线报告「错误链 6/6 完成」的复核提示（不在本片段的审计范围，仅供 Reviewer 关注）**

基线报告 §五与 §六判定「错误链 6/6 有独立 `impl Operator` 文件，Relay/Direct 全部接线」。本片段在判定第 5 张图时对这一点产生了怀疑，并给出可复现的反证：

| 问题 | 命令 | 输出 |
|---|---|---|
| err01..err06 文件里是否有 `impl Operator` / `pipeline_runtime::Operator` 引用？ | `grep -n "impl Operator\|pipeline_runtime" v3/crates/routecodex-v3-runtime/src/operation_runner/operators/err0*.rs \| wc -l` | **0** |
| 全仓是否有 `Err01Operator`..`Err06Operator` 这类 Operator struct？ | `grep -rn "Err0[1-6]Operator" v3/crates/ --include=*.rs \| wc -l` | **0** |
| `run_v3_err0*_operator` 返回什么？ | `sed -n '15,25p' .../err01_source_raised.rs` | `Result<(Value, V3Error01SourceRaised), OperationRunnerError>` —— 普通 fn，**非 `impl Operator::execute`** |
| `precompiled.rs` 是否有 `run_precompiled_error_graph`？ | `grep -n "^pub fn run_precompiled" precompiled.rs` | 只有 `run_precompiled_request_graph`（:483）、`run_precompiled_response_graph`（:527）**两个**，**没有 error 版** |
| `run_whole_graph(V3OperationGraph::Error, ...)` 有调用者吗？ | `grep -n "run_whole_graph" precompiled.rs` | 仅 `:487`（Request）+ `:531`（Response），**Error 分支零调用** |
| err01..err06 被谁消费？ | `grep -rn "run_v3_err01_source_raised_operator\|run_v3_error_02_to_05_decision_operators\|run_v3_error_06_terminal_projection_operator" v3/crates/ --include=*.rs \| grep -v tests` | 多个调用点：`hooks.rs:1340`、`provider_failure_runtime_policy_health.rs:10/432/961`、`kernel/direct_runtime_helpers.rs:140/190`、`gemini_relay_runtime.rs:810`、`responses_relay_runtime_inner.rs:502`、`openai_chat_relay_runtime.rs:612`、`responses_relay_failures.rs:488`、`error_decision.rs:85` |

**结论：err01..err06 是**已实现为普通函数**（`run_v3_error_0N_*_operator`）、**已注册到 `OPERATOR_NAMES` 白名单**（`precompiled.rs:23-28`）、**图契约已 `include_str!` 进 `ERROR_GRAPH_JSON`**，但**从未被实现为 `pipeline_runtime::Operator` trait**，也**从未被 `run_whole_graph(Error)` 整图执行**。它们的「接线」是**通过裸函数调用**（`hooks.rs:1340`、`kernel/direct_runtime_helpers.rs:140/190` 等），而不是通过 `Operator::execute` 协议。

这与基线报告对请求链节点 2/5 的判定（"仅名字存在、无生产 `Operator` 实现"）在**技术上属于同一类**，但基线报告**对请求链用同一把尺子判「未算子化」、对错误链却判「6/6 完成」** —— 存在双重标准。

**本片段不做错误链完整审计**（超出任务范围），只把这一发现作为方法学更正记录在此，建议 Reviewer 或后续审计任务**专门复核「错误链是否真的经 Operator trait 接线」**。如果复核结论与基线不一致，§六的「错误链 6/6 完成」需要降级为「6/6 已有等价 Rust 函数 + 已注册到 `OPERATOR_NAMES`，但无 `impl Operator`、无整图执行」。

#### C.0.4 复现命令（推荐替代宽松 grep）

```bash
# 判据并集：宏生成的 Operator + 手写 impl + OPERATOR_NAMES 白名单
grep -rn "define_graph_callback_operator!" v3/crates/ --include=*.rs | grep -v macro_rules  # 8 处
grep -rn "impl Operator for" v3/crates/ --include=*.rs                                       # 4 处
sed -n '22,42p' v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs          # 20 项白名单

# 整图执行调用者（只回答「是否整图跑」这一维度）
grep -rn "run_precompiled_request_graph\|run_precompiled_response_graph" v3/crates/ --include=*.rs | grep -v tests
# 只有 relay_runtime_core.rs:787 一处生产调用（响应链）
```

### C.1 汇总（逐节点精确计数，2 + 13 + 5 + 39 = 59）

| 判定 | 节点数 | 明细 |
|---|---|---|
| **真 `impl Operator`（宏生成 + 白名单 + 生产整图构造）** | **2** | `dsh-responses-function-call-terminal` 的 `govern_chat_response`（`hub_v1/resp_chat_process_03_governed.rs:22-25` → `relay_runtime_core.rs:724` 构造）+ `frame_committed_client_response`（`hub_v1/server_resp_outbound_06_client_frame.rs:7-12` → `relay_runtime_core.rs:770` 构造） |
| **裸函数伪装（符号存在，非 Operator trait，不在白名单）** | **13** | `provider-multi-interface-wiring` 6（4 个 config 函数 `config/lib.rs:83/87/93/99` + `expand_candidates` 方法 `target/lib.rs:606` + `select_available*` 方法 `target/lib.rs:956/974/992/1205`）；`responses-namespace-shell-roundtrip` 2（`write_client_frame` × 2，命中的是 hooks WebSocket 帧函数，**同名不同义**）；`responses-sse-client-frame-commit` 5（`collect_direct_sse_attempt_*` / `seal_after_validated_terminal` / `record_disconnect` / `V3ClientSseChannelStream::drop` / `V3AttemptReservation::drop`） |
| **「白名单内但裸函数」特例** | **5** | `responses-sse-client-frame-commit` 的 err01..err05 —— 已进 `OPERATOR_NAMES`（`precompiled.rs:23-27`），有普通 fn `run_v3_err0N_*_operator` 被生产直接调用（`hooks.rs:1340` / `kernel/direct_runtime_helpers.rs:140,190` 等），**但无 `impl Operator`、无 `run_precompiled_error_graph`、无整图执行**。之所以单列：它们是唯一「名字对得上 + 有生产调用点 + 但协议层不是 Operator」的形态 |
| **仅登记未实现（0 命中）** | **39** | `provider-cooldown-recovery` 9 + `provider-listener-health` 3 + `provider-multi-interface-wiring` 1（`resolve_route_interface_scope`，`grep -rn "fn resolve_route_interface_scope" v3/crates/` = **0**）+ `responses-namespace-shell-roundtrip` 11（含 `test.consumer.*` 2 个**设计意图**）+ `v3.provider_usage_persistence` 4 + `v3.provider_usage_persistence_closeout` 6 + `v3.provider_usage_query` 4 + `dsh-terminal` 1（`project_completed_function_call_response`） |
| **合计** | **59** | 9+3+7+13+10+4+6+4+3 = 59，与 `python3` 脚本逐图节点计数一致 |

- `dagpipe graph validate` **9 张全部 VALID**（证据见 D.5）——治理脚本只做**拓扑与 schema_ref 引用校验**，不校验 operator 实现是否存在于 Rust（也不校验名字是否在 `OPERATOR_NAMES` 白名单）。**「静态图 VALID」与「算子已实现」是两个互相独立的维度**，与基线报告 §7.1 建议的「区分 executed_as_whole_graph / executed_as_node_slice / bypassed」属同一类治理盲区在非 request/response/error 图上的复现。
- 值得注意的结构性事实：**`precompiled.rs:22-42` 的 20 项 `OPERATOR_NAMES` 白名单是本仓唯一的「算子准入闸门」**。9 张图里 59 个节点声明的 operator 名，除 `govern_chat_response` / `frame_committed_client_response` 与 err01..err05 之外，**没有任何一个在名单内**；因此在当前实现下，这 52 个节点**在架构上不可能被 `operation_runner` 执行**，无论 Rust 侧是否有同名函数。这一点比「有/无实现文件」更能解释为什么这些图是「文档级装饰」。

---

## D. 证据索引（可复现 grep 命令 + 输出摘要）

### D.1 协议检测相关

```bash
# 字面符号确认不存在
grep -rn "detect_protocol\|protocol_detect\|infer_protocol\|detect_endpoint_kind\|EndpointKind" v3/crates/ --include=*.rs | wc -l
# 0

# 4 处独立端点→协议实现
grep -n "fn entry_protocol_binding_for_endpoint\|fn entry_protocol_endpoint_pattern_matches" v3/crates/routecodex-v3-config/src/types.rs
# 1018 / 1178
sed -n '1665,1678p' v3/crates/routecodex-v3-server/src/console/impl_bulk.rs
sed -n '575,591p'   v3/crates/routecodex-v3-runtime/src/diagnostics.rs
sed -n '736,755p'   v3/crates/routecodex-v3-virtual-router/src/lib.rs

# Gemini stream 后缀字面量重复
grep -rn "streamGenerateContent" v3/crates/ --include=*.rs | grep -v "/tests/" | grep -v tests.rs
# 10 行 / 8 文件（config/types.rs:1189, runtime/diagnostics.rs:584, gemini_relay_runtime.rs:1060,
#                relay_runtime_core.rs:1082, endpoint_handlers.rs:139, lib.rs:2032,
#                executors.rs:850, console/impl_bulk.rs:1670）

# 请求体形状检测（单一 owner）
grep -n "fn v3_hub_inbound_history_field" -A 20 v3/crates/routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs | head -25
# req_inbound_02_normalized.rs:36-56 注释原文 "The single decision..."

# WebSocket beta header
grep -n "fn has_responses_websocket_beta" -A 10 v3/crates/routecodex-v3-server/src/websocket.rs
# 838-847
```

### D.2 认证相关

```bash
# OAuth refresh 状态机（行号已复核）
sed -n '14,20p' v3/crates/routecodex-v3-oauth/src/resolver.rs        # IdentityState（2 字段）
sed -n '232,295p' v3/crates/routecodex-v3-oauth/src/resolver.rs      # resolve_oauth 的 5 个状态转移
sed -n '185,192p' v3/crates/routecodex-v3-oauth/src/resolver.rs      # V3OAuthRefreshClient trait（mock 注入点）
grep -n "struct IdentityState\|pub struct V3OAuthResolution\|pub trait V3OAuthRefreshClient\|async fn resolve_oauth\|fn needs_refresh\|async fn refresh_credential\|struct StoreFileLock" v3/crates/routecodex-v3-oauth/src/resolver.rs
# 14 / 44 / 185 / 232 / 561 / 572 / 117

# Active-key 队列（已登记未算子化）
sed -n '122,260p' v3/crates/routecodex-v3-target/src/active_keys.rs   # V3ActiveKeySelectionState + Pool(8 字段)
grep -n "routecodex.v3.target.V3ActiveKeySelectionState" docs/architecture/dags/v3.active_key_selection_control.graph.json
# 66 —— operator 名登记，但 impl Operator 0 处

# API key 失败分类（纯函数）
grep -n "fn classify_v3_active_key_failure\|fn plan_v3_active_key_recovery" v3/crates/routecodex-v3-error/src/active_keys.rs
# 86 / 133

# Provider secret 解析的 2 写
sed -n '14,25p'   v3/crates/routecodex-v3-provider-responses/src/transport/request_metadata.rs
sed -n '517,532p' v3/crates/routecodex-v3-provider-responses/src/transport.rs
sed -n '2297,2309p' v3/crates/routecodex-v3-provider-responses/src/transport.rs
```

### D.3 速率/容量 6 文件判定

```bash
# 6 文件规模
wc -l v3/crates/routecodex-v3-runtime/src/{execution_control.rs,provider_action_gate.rs,provider_cooldown_rescue.rs,provider_precool_hold.rs,provider_probe_lifecycle.rs,attempt_recovery.rs}
# 1170 / 1115 / 146 / 140 / 478 / 542

# provider_cooldown_rescue.rs 全文 cfg(test)
grep -n "cfg(test)" v3/crates/routecodex-v3-runtime/src/provider_cooldown_rescue.rs
# 7, 14（整个 impl 块被 #[cfg(test)] 包裹）
grep -n "include!" v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy.rs
# 2516 include!("provider_cooldown_rescue.rs");

# provider_action_gate 的生产消费者（更正原稿「0 消费者」的错误结论）
grep -rn "action_gate" v3/crates/routecodex-v3-runtime/src --include=*.rs | grep -v "provider_action_gate.rs" | grep -v tests
# provider_failure_runtime_policy.rs:1129        action_gate: V3ProviderActionGate   ← 字段
# provider_failure_runtime_policy_health.rs:802  self.action_gate.record_provider_success(...)
# provider_failure_runtime_policy_health.rs:854  self.action_gate.record_failure_with_minimum_delay(...)
# provider_failure_runtime_policy_health.rs:118/130/151/169/1369  V3ProviderActionGate::default()

# 生产调用链上游（SSE post-commit 失败 → action_gate）
grep -rn "record_post_commit_provider_stream_failure_from_source_for_interface" v3/crates/ --include=*.rs | grep -v health.rs
# gemini_relay_runtime.rs:819
# openai_chat_relay_runtime.rs:621

# 反例：record_failure_and_wait（异步等待版）确实只有测试用
grep -rn "record_failure_and_wait" v3/crates/ --include=*.rs | grep -v action_gate.rs
# tests/provider_action_gate_contract.rs:73, 320, 325
# → **双 API 只用一个**：同步版 record_failure_with_minimum_delay 生产在用，异步版 record_failure_and_wait 只有测试

# 冷却到期判定的单一权威
grep -rn "blocked_until_ms.is_some_and\|next_probe_at_ms.is_some_and" v3/crates/ --include=*.rs | grep -v tests
# 5 处全部在 provider-responses/health/probe_schedule.rs:306-310 + health/runtime_projection.rs:145,152,181,203

# V3ProviderActionGateMode 阶梯
grep -n "Isolated\|Medium\|Sustained" v3/crates/routecodex-v3-runtime/src/provider_action_gate.rs | head -10
# 141-146 (enum), 372, 420, 481, 536, 598-600 (transition), 903-911 (mode_delay_ms)
```

### D.4 日志/观测重复

```bash
# 客户端响应快照 7 写
grep -rn '"object": "routecodex.v3.client_response_snapshot"' v3/crates/ --include=*.rs | grep -v tests
# live_snapshot.rs:154, 750, 964, 1012, 1530
# executors.rs:212
# kernel/direct_protocol_plan.rs:433

# persist_v3_codex_sample_payload 调用样板
grep -rn "persist_v3_codex_sample_payload(" v3/crates/ --include=*.rs | grep -v tests | wc -l
# 18 处（定义 1 + 调用 17）

# capture_v3_*_response 平行 fn
grep -n "^pub(crate) fn capture_v3_" v3/crates/routecodex-v3-server/src/live_snapshot.rs v3/crates/routecodex-v3-server/src/live_snapshot_projections.rs
# live_snapshot.rs: 640, 688, 951, 994, 1515, 1561, 591
# live_snapshot_projections.rs: 13

# request-id 分配样板
grep -rn "match allocate_v3_console_request_id\|match allocate_v3_console_request_identity" v3/crates/routecodex-v3-server/src --include=*.rs | grep -v tests
# 11 处（lib.rs:1882, 1906, 1924, 1944; websocket.rs:34, 58, 76, 91; frames/http_json.rs:433, 458; endpoint_handlers.rs:72）

# endpoint_trace 2 写
sed -n '73,97p' v3/crates/routecodex-v3-server/src/endpoint_trace.rs
```

### D.5 9 张图 operator 存在性

```bash
# dagpipe 治理（9 张图全部 VALID）
for g in provider-cooldown-recovery provider-listener-health provider-multi-interface-wiring \
         responses-namespace-shell-roundtrip responses-sse-client-frame-commit \
         v3.provider_usage_persistence v3.provider_usage_persistence_closeout v3.provider_usage_query; do
  dagpipe graph validate docs/architecture/dagpipe/graphs/$g.graph.json | head -1
done
dagpipe graph validate docs/architecture/dagpipe/dsh-responses-function-call-terminal.graph.json | head -1
# 每张输出 "valid DAG: ... (N nodes, M edges, K waves)"

# 批量检查所有 operator 名在 v3/crates/ 的命中数
python3 - <<'PY'
import json, glob, subprocess
for p in sorted(glob.glob('docs/architecture/dagpipe/graphs/*.json')) + \
         sorted(glob.glob('docs/architecture/dagpipe/*.graph.json')):
    d = json.load(open(p))
    if d['id'] in ('v3.operation_runner.request','v3.operation_runner.response','v3.operation_runner.error'):
        continue
    zero = []
    for n in d.get('nodes') or []:
        op = n['operator']
        r = subprocess.run(['grep','-rn','--include=*.rs',op,'v3/crates/'],capture_output=True,text=True)
        if len(r.stdout.splitlines()) == 0:
            zero.append(op.split('.')[-1])
    print(f"{d['id']}: nodes={len(d['nodes'])} zero_hit={len(zero)}/{len(d['nodes'])}")
    if zero: print('   ', zero)
PY
# provider-cooldown-recovery: nodes=9 zero_hit=9/9
# provider-listener-health: nodes=3 zero_hit=3/3
# provider-multi-interface-wiring: nodes=7 zero_hit=1/7 (resolve_route_interface_scope)，其余 6 命中但全是裸函数
# responses-namespace-shell-roundtrip: nodes=13 zero_hit=11/13（另 2 个 write_client_frame 命中 hooks 的 WebSocket 帧函数，同名不同义）
# responses-sse-client-frame-commit: nodes=10 zero_hit=0/10（符号全存在，但 0 个是 impl Operator：5 个 err 普通 fn + 5 个裸函数/方法/Drop）
# v3.provider_usage_persistence: nodes=4 zero_hit=4/4
# v3.provider_usage_persistence_closeout: nodes=6 zero_hit=6/6
# v3.provider_usage_query: nodes=4 zero_hit=4/4
# dsh-responses-function-call-terminal: nodes=3 zero_hit=1/3 (project_completed_function_call_response)

# ⚠ 注意：上面脚本只判「符号是否存在」。**符号存在 ≠ 是 Operator**。
# 判 Operator 必须再用下面三条：

# ① 手写 impl（只有 4 处，其中 2 处是 precompiled 的通用包装）
grep -rn "impl Operator for" v3/crates/ --include=*.rs
# operation_runner/operators/capture_client_json.rs:13        (CaptureClientJsonOperator)
# operation_runner/operators/project_standard_provider_request.rs:50 (ProjectStandardProviderRequestOperator)
# operation_runner/precompiled.rs:121                        (ScopedOperatorSlot — 通用槽)
# operation_runner/precompiled.rs:369                        (ArcOperator — 通用槽)

# ② 宏生成（8 个调用点，生成 impl<F> Operator）
grep -rn "define_graph_callback_operator!" v3/crates/ --include=*.rs | grep -v "macro_rules"
# operation_runner/operators/project_standard_provider_request.rs:13
# operation_runner/provider_request.rs:6, 10, 14
# hub_v1/provider_resp_compat_02_provider_compat.rs:15
# hub_v1/resp_inbound_02_normalized.rs:13
# hub_v1/resp_outbound_05_client_semantic.rs:8
# hub_v1/resp_chat_process_03_governed.rs:22
# hub_v1/server_resp_outbound_06_client_frame.rs:9
# 宏体：operation_runner/mod.rs:37 macro_rules! / :51 impl<F> pipeline_runtime::Operator

# ③ 白名单（真正的准入闸门：不在其中的名字，operation_runner 一律拒绝）
sed -n '22,42p' v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs
# 20 项：err01..err06 + 14 个 operation.*

# ④ err 族的真实形态（关键反证：无 impl、无 error 整图）
for f in err01_source_raised err02_classified err03_target_local_action \
         err04_target_exhaustion err05_execution_decision err06_client_projected; do
  printf "%s: " "$f"
  grep -c "pipeline_runtime\|impl Operator" \
    v3/crates/routecodex-v3-runtime/src/operation_runner/operators/$f.rs
done
# err01_source_raised: 0
# err02_classified: 0
# err03_target_local_action: 0
# err04_target_exhaustion: 0
# err05_execution_decision: 0
# err06_client_projected: 0     ← 6 个文件全是 0，无一个 impl Operator

grep -n "^pub fn run_precompiled" v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs
# 483: run_precompiled_request_graph
# 527: run_precompiled_response_graph
# **没有 run_precompiled_error_graph** —— 错误图无法被整图执行

grep -n "run_whole_graph" v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs
# 286: fn run_whole_graph(...)
# 487: 调用 (V3OperationGraph::Request, ...)
# 531: 调用 (V3OperationGraph::Response, ...)
# **Error 分支零调用**
```

### D.6 共享状态交叉引用（Q3）

```bash
# 6 个 runtime 文件共同读写的 struct
grep -rn "V3RequestExecutionControl" v3/crates/routecodex-v3-runtime/src --include=*.rs | grep -v tests | grep -v "execution_control.rs"
# attempt_recovery.rs:2, 7, 132, 141  → 读 flight_record
# provider_failure_runtime_policy.rs  → 经 use 引入
# kernel/*                            → 传递

# 它们没有共享 cooldown 字段：cooldown_until_ms 只在 provider-responses/health.rs 域内
grep -rn "cooldown_until_ms" v3/crates/routecodex-v3-runtime/src --include=*.rs | grep -v tests
# provider_precool_hold.rs:28, 59, 105, 125, 137 （都只是从 store 的 projection 读取，不写）
# provider_failure_runtime_policy.rs:1071, 1279（都只是转发给 store）
# kernel/direct_runtime_helpers.rs:1115（测试里的 fake reader）
# 结论：cooldown_until_ms / next_probe_at_ms / blocked_until_ms 的**权威写入**只在
#       provider-responses/health/probe_schedule.rs 与 provider-responses/provider_cooldown_probe.rs
#       runtime 侧 6 个文件**没有一份自己维护 cooldown 状态**，只是读 projection 或转发调用
```

---

## E. 反向结论：明确不该抽算子的 5 处

- **XCUT-NA-01**：`error/active_keys.rs:86-160` `classify_v3_active_key_failure` / `plan_v3_active_key_recovery` 是**纯函数分类器 + 决策器**（合计 75 行，无状态，无副作用），签名清晰、单测完整。抽算子只增加一层包装，无收益。它们是 err02/err05 链路的辅助决策，不属于横切关注点。
- **XCUT-NA-02**：`provider-responses/health/probe_schedule.rs:234-330` + `health/runtime_projection.rs:145-203` 是 cooldown 到期判定的**单一权威**（全仓 5 处 `blocked_until_ms.is_some_and(|u| u > now_ms)` 形式全部在这两个文件），**不存在跨文件重复**。抽算子只是换个文件，无去重收益。
- **XCUT-NA-03**：`runtime/attempt_recovery.rs:54-99` `Episode { compat_replay_used: bool, oauth_replay_used: bool }` 是**两个一次性 flag**（每次 attempt 重建），不是状态机。抽算子的边际成本高于收益。
- **XCUT-NA-04**：`runtime/provider_precool_hold.rs:1-140` `defer_provider_health_action` 是**纯投影**（输入 action + projection，输出 `V3ProviderFailureRecord`），无状态跃迁、无副作用、单一消费者。已是最小形态。
- **XCUT-NA-05**：`runtime/projection_drop_log.rs:26` `V3ProjectionDropRecord` 是**结构体 + 2 构造器（`:58` `new` / `:82` `new_response_drop`）+ 1 序列化器（`:106` `to_json_line`）**；`:209` `restamp_and_emit` 与 `:234` `restamp_response_and_emit` 是 request/response 两个 emit 入口（**同构但不完全重复**，因为 `stage` / `bodyKind` 语义不同）。该模块的设计注释明确「stage 3 不得报错、不得混入 debug 日志」这一不变量；抽算子反而会稀释这一契约，且两入口的语义差异若被抹平会引入回归风险。**判定：不改。**

---

## F. 优先级汇总

| 优先级 | 候选 | 主题 | 主要收益 |
|---|---|---|---|
| **P0** | XCUT-GAP-01 | 端点路径 → entry_protocol 归一化（含 XCUT-GAP-11 console label） | 删除 4 处字面重复（51 行），新增端点只改一处；直接可挂 `provider-multi-interface-wiring.graph.json` |
| **P1** | XCUT-GAP-02 | Gemini stream 后缀判定 | **10 写收敛为 1**；修复 `relay_runtime_core.rs:1082` / `endpoint_handlers.rs:139` / `lib.rs:2036` 三处不处理 `?alt=sse` 的潜在 bug（`v3_direct_gemini_codec.rs:356-361` 已是正确形态，可提升为 pub 直接复用） |
| **P1** | XCUT-GAP-03 | OAuth refresh 状态机算子化 | 0 去重；`resolver.rs:232` 的 5 个状态转移（`:255/261/265/273/287`）当前只能端到端测，算子化后可用 `:185` 的 `V3OAuthRefreshClient` mock 逐状态单测 |
| **P1** | XCUT-GAP-04 | 客户端响应快照捕获管道 | 删除 7 份 json! 样板（约 -160 行）；`routecodex.v3.client_response_snapshot` 形状单点化 |
| **P1** | XCUT-GAP-08 | Active-key 队列选择算子（已登记未实现） | 治理闭环：`dags/v3.active_key_selection_control.graph.json` 已登记但无 `impl Operator` |
| **P2** | XCUT-GAP-05 | Request ID 分配样板 | 11 处 × 4 行 → 1 处 helper；错误路径单点化 |
| **P2** | XCUT-GAP-06 | Provider action gate 算子化 | 0 去重；让 1115 行状态机（当前仅 SSE post-commit 一条生产链路）对外可见；顺便收敛「双 API 只用一个」的遗留 |
| **P2** | XCUT-GAP-07 | Provider probe schedule tick | 0 去重；消除 `provider_cooldown_rescue.rs`（全 `#[cfg(test)]`）与 `provider_probe_lifecycle.rs:411`（`#[cfg(test)]`）两份测试代码的不一致 |
| **P2** | XCUT-GAP-12 | Provider usage persistence / closeout / query（14 个已登记未实现） | 治理闭环：3 张图已写契约，仅缺 Rust 挂接 |
| **P3** | XCUT-GAP-09 | Provider secret 解析的 provider-type dispatch | 13 行删除；`x-goog-api-key` 等字面量收敛；discovery 侧 `provider_type: &str` 提升为 `V3ProviderAuthType` enum |
| **P3** | XCUT-GAP-10 | endpoint_trace handoff 合并 2 写 | 25 行 → 12 行；trait 抽取 |

**合计候选：12 个（P0×1 / P1×4 / P2×4 / P3×2，另 XCUT-GAP-11 已合并进 GAP-01）。**

---

## G. 与其他 worker 的边界

- 本片段覆盖：协议检测、认证、速率/容量、日志/观测、9 张非 request/response/error 图的实现真伪
- **必答问题索引**：Q1 → **A.3**；Q2 → **A.4**；Q3 → **A.1**；Q4 → **A.2**；Q5 → **C + C.0 + C.1**
- 不覆盖：SSE 帧边界与协议流细节（SSE worker 负责）、请求链 9 节点与响应链 5 节点的算子化（基线报告 §3/§4 已覆盖）、kernel/tools 状态机（kernel-tools worker 片段 `2026-12-02-operator-gaps-kernel-tools.md`）
- **越界提示（需 Reviewer 决定）**：C.0.3 记录了「err01..err06 无 `impl Operator`、无 error 整图执行」的证据，与基线「错误链 6/6 完成」的措辞有张力。本片段**未做错误链完整审计**，仅留证；若 Reviewer 认为需要，应另开任务复核。
- 本片段只读；唯一写入是本文件（`docs/audits/fragments/2026-12-02-operator-gaps-crosscutting.md`）
