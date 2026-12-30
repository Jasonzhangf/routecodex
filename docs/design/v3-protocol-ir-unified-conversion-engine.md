# V3 统一协议转换引擎与类型化 Protocol IR 设计

- 状态：四协议 JSON 适配与 SSE 事件表已完成并合入，SSE 流式 item 类型化与生产切换待实施（2026-12-28）
- 决策来源：RouteCodex 当前会话用户逐项确认（grill-me 设计对齐）
- 需求编号：`routecodex-v3-unified-protocol-ir`
- 范围：V3 协议转换层（Relay/Direct 共用的请求、响应、流式事件语义转换）
- 关联合同：[透明代理合同](../agent-routing/15-transparent-proxy-contract.md)、[错误与幂等合同](../agent-routing/16-error-and-idempotency-contract.md)、[完成合同](../agent-routing/05-foundation-contract.md)

本设计只规定目标架构、边界、迁移顺序和验收门槛；具体表字段命名、Rust 类型名和首批 fixture 在实现阶段按本文约束细化，任何偏离必须先更新本文。

## 1. 背景与审计结论

当前 V3 的协议转换同时存在以下结构：

1. `routecodex-v3-protocols/src/stage_tables.rs` 已有六阶段共用引擎（`run_stage` / `run_stage_with_context`），六张阶段表共 225 条规则，但操作只覆盖顶层字段的 `Copy`、`CopyIfAbsent`、`Preserve`、`RenameIfAbsent`、`Const`、`CopyOrConst`、`ContextCopy`、`ContextCopyIfPresent`、`ContextMerge`、`Drop`，根输入必须是 JSON object，不能递归描述嵌套消息、内容块、工具调用、推理、usage 和 SSE 事件。大量规则通过 `context.*` 接收 codec 预先算好的嵌套结果，因此表实际只是顶层外壳。
2. `routecodex-v3-protocols/src/protocol_tables.rs` 是另一套加载/查询子系统，包含 8 张 value/field/whitelist 表，有自己的查询 API；`stage_tables` 与 `protocol_tables` 不共享同一注册表和完备性模型。
3. SSE 事件表由 `sse_trees/sse_table_engine.rs` 和终端状态机、三份协议 SSE tree 以及 tool markup 解析/重写共同实现，是第三套规则体系。
4. 真正的嵌套协议转换仍主要由手写 codec 和 outbound format 完成。以 main `043015a513` 快照估算，`hub_v1/codecs` 约 2.2 万行、`operators/outbound_format` 约 5,200 行；按 `V3HubProviderWireProtocol::` 的协议枚举分支引用约 293 处。该快照只用于说明重复转换面，不作为长期 LOC 合同。
5. 当前 canonical 不对称：请求 canonical 只有 `V3HubRequestSemanticProtocol::Chat`，响应 canonical 是 Responses semantic。因此 Responses 请求走 Relay 时存在 `Responses -> Chat -> Responses` 的双重转换，Anthropic/Gemini/OpenAI Chat 也各有成对的请求/响应转换逻辑。
6. 结论：可以收敛为**一个统一转换引擎 + 一套统一注册表 + 协议对称的适配表**；但不能把所有内容压成一张平铺字段表。必须引入协议中立的类型化语义 IR、能处理递归节点和有限条件的规则模型，以及少量共享语义 hook。

## 2. 目标

- 用同一个引擎执行所有协议请求/响应/流式事件的 wire <-> canonical 转换。
- 用一套统一注册表承载协议适配表、字段/节点/枚举映射和后续流式事件表，消除 `stage_tables`、`protocol_tables`、`sse_table_engine` 多套机制并行。
- 协议适配以对称的 `decode(协议 wire -> IR)` / `encode(IR -> 协议 wire)` 表表达，消除按协议对重复编写的转换函数和双重 canonical 转换。
- 保持透明代理合同：可表示字段完整转换，未知字段进入不透明扩展载荷继续透传，不可表示字段产生显式 typed 丢弃诊断，禁止静默丢失；控制状态不得进入业务 payload。
- 满足零拷贝方向：wire JSON 只解析一次为紧凑类型化 IR，阶段间通过借用修改或所有权移动流转，outbound 直接从 IR 编码，不回退 `serde_json::Value` 树往返或深拷贝。
- 为 SSE 流式事件预留同一 IR/引擎/注册表模型，第二阶段直接接入。

## 3. 已确认架构决策

### 3.1 类型化 Protocol IR

- 新建独立 crate：`v3/crates/routecodex-v3-protocol-ir`，低依赖，不依赖 runtime/provider 层；由 `routecodex-v3-protocols`、`routecodex-v3-runtime` 及后续 Direct/SSE 适配器共同依赖。
- 采用**协议中立统一 IR**，不偏向 Chat、Responses、Anthropic 或 Gemini。至少包含：
  - `CanonicalRequest`
  - `CanonicalResponse`
  - `CanonicalStreamEvent`（本阶段即定义类型，第二阶段实现 SSE 适配器）
- 对话历史采用**有序规范 Item 流**：`Message`、`ToolCall`、`ToolResult`、`Reasoning` 等，保留原始顺序和工具调用/结果邻接关系；各协议编码时再组合成各自的 messages/contents/input items。
- 核心节点强类型：role/message、content parts、工具声明与工具调用/结果、推理配置与推理内容、采样参数、usage、finish/status、错误/状态信息。
- 工具模型：function/custom 工具强类型；hosted/内置工具使用强类型身份（kind/name 等）加不透明配置载荷，跨协议只在表声明可映射时转换，不可表示走显式丢弃诊断。
- **核心强类型 + 扩展载荷**：每个节点保留未知字段和不透明扩展载荷（原始 JSON 片段），跨阶段完整透传，不做静默字段裁剪。
- IR 只承载业务语义。模型路由/选择、headers/auth、provider endpoint、重试、健康、transport/provider compat 策略继续归 runtime/provider 层，不进入 IR。

### 3.2 单引擎、单注册表与适配表

- 引擎直接按 schema 描述符把 wire JSON 解析/投影到类型化 IR，并直接从类型化 IR 编码回 wire JSON；不先构造通用 JSON `Value` AST 再二次转换为 IR。
- 表只能使用有限声明式谓词：字段存在、枚举值、目标协议能力、节点类型。禁止任意表达式、脚本或协议专属任意回调。
- 结构级通用算子由引擎在 Rust 中实现；不可表化的语义能力注册为共享能力 hook，表按 hook ID 引用并声明输入/输出节点。hook 按能力分组（如工具调用配对、推理签名、usage 计算、SSE 终态），不提供按协议分支的 hook。表引用未知 hook 属于加载/编译错误。
- 所有协议共用**一个注册表**和同一套 schema；注册表内每个协议提供对称的 `decode` / `encode` 适配表，可按协议/方向分文件，不做 N×N 协议对表。
- 表文件以 JSON 为唯一真源，使用 `include_str!` 编译期嵌入，`OnceLock` 首次加载并 schema 校验，失败 fail-fast；热路径不读文件、不热更新。
- **完备性门禁**：对每个协议、每个 IR 节点和核心字段，适配表必须明确声明以下三者之一：
  1. 直接映射/字段规则；
  2. 引用已注册算子或 hook；
  3. 显式不支持策略及丢弃诊断。
  缺失声明、重复映射、未知 hook、非法枚举或 schema 违规在加载/编译期直接失败。

### 3.3 零拷贝与内存边界

- wire JSON 只解析一次为紧凑类型化 IR（所有权容器使用可移动的 `String`/`Box<str>`/`Box<[T]>` 等紧凑形态，避免不必要的 `Arc` 或树复制）。
- 阶段内优先原地修改或移动所有权；不得在阶段间复制完整响应树。
- Outbound 直接从类型化 IR 编码到 wire 输出；不得为了复用旧算子而回退到 `serde_json::Value` 深拷贝或树往返。
- 扩展载荷保留原始 JSON 片段；解码后也只拷贝一次，后续透传不再重复序列化/反序列化。
- 第二阶段 SSE 增量事件在完整 attempt 缓冲与不向客户端透传错误的前提下实现，不采用会破坏错误透明性的窗口式半帧投影。

### 3.4 透明性与错误/丢弃语义

- Inbound 做完整无损归一化：所有可解析字段进入 IR，未知字段进入扩展载荷，不以字段筛选拒绝合法请求。
- Outbound 按目标协议可表示性投影：无法表示的业务字段记录显式 typed 诊断并从 provider wire 省略，已映射部分继续运行；不得静默丢弃，不因 allowlist 缺项单独本地中止或改写 Provider 选择。
- 真正的结构冲突、非法配对、控制泄漏、协议能力失败返回各自 owner 的 typed error；Provider HTTP 错误与 Provider 业务响应继续严格区分。
- 引擎不审判模型生成的非法工具参数或业务内容，保持现有透明代理语义。

### 3.5 迁移与切换

- 采用**多 PR 渐进迁移**，不保留长期运行态双轨开关。
- 实施顺序已确认：
  1. PR 1：只落地 `routecodex-v3-protocol-ir` crate、类型化 IR、引擎、统一注册表、schema/完备性门禁、差分与分配/拷贝计数测试骨架；**不切换任何生产路径**。
  2. 首个迁移协议：**Responses**（请求与响应 JSON）。
  3. 之后依次：**OpenAI Chat -> Anthropic -> Gemini**。
  4. 四协议 JSON 完成后，第二阶段把 SSE 事件接入同一注册表和引擎。
- 逐协议迁移期间，已迁移协议与未迁移协议之间的混合组合通过临时桥 `新 IR <-> 旧 canonical（请求 Chat / 响应 Responses）` 衔接；临时桥只服务混合协议对，四协议全部迁完立即删除。
- 每个协议切换前必须满足验收门槛后，才切换并删除该协议被取代的旧 codec/旧表；不做长期双路径。
- 四协议 JSON 与 SSE 全部迁移后，删除 `stage_tables`、`protocol_tables`、`sse_table_engine` 及各协议手写转换实现中的被取代部分；旧路径删除前不得宣称迁移完成。

## 4. 目标模块结构

`v3/crates/routecodex-v3-protocol-ir` 承担 IR、引擎、注册表和共享 hook，不承载 runtime 生命周期、provider 网络、路由或配置解释：

- `model/`：`CanonicalRequest`、`CanonicalResponse`、`CanonicalStreamEvent`、有序 Item、Content Part、Tool、Reasoning、Usage、Finish/Status、`Extensions` 等类型。
- `engine/`：schema 描述符、表解释器、递归节点遍历、有限谓词求值、通用结构算子、wire <-> IR 编解码、类型化诊断收集。
- `registry/`：表文件注册、`include_str!` 加载、schema 校验、完备性校验、按协议/方向查询适配表。
- `hooks/`：共享能力 hook 注册表及 trait；表通过 ID 绑定。
- `diagnostics/`：typed drop/representability/schema 诊断。
- `tables/`：JSON 表真源与 schema（具体目录和命名在 PR 1 冻结）。

表适配的协议枚举至少覆盖：`openai_chat`、`responses`、`anthropic`、`gemini`。

## 5. 验证与验收

### 5.1 PR 1（非运行时骨架）门槛

- `cargo test -p routecodex-v3-protocol-ir` 覆盖：IR 构造/透传、表加载 fail-fast、合规 schema、完备性缺失/重复映射/未知 hook/非法枚举失败、有限谓词、共享 hook 绑定、未知字段扩展载荷保留、丢弃诊断生成。
- 差分测试骨架与分配/拷贝计数门禁可运行；未接入生产路径时不得制造伪生产通过结论。
- 更新 workspace member、runtime module registry、function/verification/call maps 与需求账本，并通过受影响架构门禁。

### 5.2 每个协议切换前门槛

1. **语义差分对等**：旧实现与新引擎对同一组输入产生等价业务语义；包含未知字段保留、扩展载荷、工具调用/结果配对、推理/签名、usage、finish/status、错误分类和 drop 诊断一致。
2. **全能力 fixture 矩阵**：覆盖该协议的核心能力及与其余协议的边界组合。
3. **现有黑盒回归**：相关 codec characterization、field parity、Relay/Direct 黑盒测试继续通过。
4. **零拷贝门禁**：用分配/拷贝计数或基准测试证明不高于旧路径的深拷贝/分配基线，热路径不引入 `Value` 树往返。
5. 只有匹配的 CI 全绿后才切换并删除旧实现；运行时路径切换需按合同完成 build/install/restart/health/同入口回放。

### 5.3 非目标

- 本设计不改变路由策略、Provider 健康/重试策略、配置解释器和透明代理合同。
- 不在阶段一接入 SSE 运行路径；只先定义流式事件类型。
- 不以运行态开关长期维持新旧双引擎；不增加脚本式转换 DSL。
- 不把控制面状态、MetadataCenter 控制资源或运行时策略塞进 IR/payload。

## 6. 风险与约束

- **类型化 IR 范围膨胀**：用协议中立核心节点 + 扩展载荷控制；hosted 工具配置保持不透明；禁止为每个 provider 特例直接增加协议专属类型。
- **表解释器性能回退**：引擎直接操作类型化节点、有限谓词静态/预编译、避免中间 `Value` 树；以分配/拷贝门禁和基准守住零拷贝目标。
- **迁移回归**：每个协议独立切换并保留差分、fixture、黑盒与零拷贝门槛；临时桥明确删除期限，禁止无限期双轨。
- **表治理漂移**：JSON 真源 + 编译期嵌入 + 加载期完备性/一致性 fail-fast；旧表和旧引擎在迁移完成后物理删除。
- **模块边界**：新 crate 只依赖低层公共类型，禁止依赖 runtime/provider；runtime 只通过其公开 API 使用 IR 和引擎。

## 7. 实施进度（2026-12-28）

- 已落地 `v3/crates/routecodex-v3-protocol-ir`：类型化 IR、单引擎、单注册表、schema/完备性校验、共享 hook 入口、decode/encode 零拷贝统计与通用结构算子。
- 四协议 JSON 适配表和全能力 fixture 均已合入：
  - Responses：PR #988；
  - OpenAI Chat：PR #991；
  - Anthropic：PR #992；
  - Gemini：PR #993。
- 每个协议都有 request/response 全能力 fixture 与 roundtrip/未知字段扩展保留断言，并断言 `raw_value_clones=0`、`deep_value_copies=0`。
- 实现阶段新增的通用引擎能力包括 `NestedList`、`PresenceEnum`、`EnumPath`、`ContentEmbeddedSpec.presence_variants`、`ItemStreamSource.text_object_wire`、`Content.collapse`、`ToolResult` 路径字段与扩展合并。
- 下一步按第 5.2 节执行：逐协议语义差分对等、现有黑盒回归、零拷贝分配门禁、生产路径切换与旧实现删除，随后把 SSE 事件接入同一注册表和引擎并最终删除 `stage_tables`、`protocol_tables`、`sse_table_engine`。
- 第二阶段 SSE 基础已开始落地：`stream_event` 节点新增声明式 `stream_variants` 映射（含有限 `match` 谓词、路径映射、嵌套 usage/response 编解码、未知字段深层合并保留与未匹配事件 Extension 透传），四协议表已覆盖 start/content/reasoning/tool-call/item/usage/complete/error 事件，`stream_events` fixture 测试验证往返与零拷贝统计；生产 SSE 路径尚未切换。
- SSE 流式 item 类型化已落地：`stream_variants` 支持 `item_discriminant` / `item_variants`，Responses 的 `response.output_item.*` 按 `type` 映射为 Message/ToolCall/ToolResult/Reasoning，Anthropic 的 `content_block_start` 把 `tool_use` / `thinking` / `redacted_thinking` 映射为 ToolCall/Reasoning，未知 item 类型保持 Opaque 并保留扩展；item 解码不再消费外层 `item.type` 字段，测试覆盖 typed item roundtrip、未知 item 回退与零拷贝统计。
- 工具参数语义归一化已落地：新增表驱动 `tool_arguments` 操作和 `wire_shape`（`json_string` / `json_value`），Chat/Responses 的字符串参数在 IR 中解析为规范化 JSON 值，Anthropic/Gemini 的 JSON 值参数保持原值；畸形参数保留原始字符串，Anthropic 通过 `malformed_wrapper_field` 包装为 `{"input": raw}`，跨四协议 roundtrip 与零拷贝断言已覆盖。
- 工具结果内容语义归一化已落地：新增表驱动 `content_path` 操作，Gemini 的 `functionResponse.response.output` 与统一 `ToolResult.content` 双向映射，其余 `functionResponse.response` 未知字段通过扩展递归深合并保留；跨四协议文本工具结果 roundtrip、Gemini 扩展字段保真及零拷贝断言已覆盖。
- 多模态内容归一化已落地：新增表驱动 `content_url` 与 `const_when` 操作，Chat/Responses 的图片 data URI 与统一 `data`/`media_type` 互转，Anthropic 自动补齐 `source.type`（base64/url），四协议 base64 图片与三协议远程图片 URL roundtrip 及零拷贝断言已覆盖。
- `tool_choice` 控制字段归一化已落地：新增表驱动 `tool_choice` 操作与协议 wire 形态（Chat/Responses 标量或命名对象、Anthropic 对象、Gemini `toolConfig.functionCallingConfig`），在 IR 中统一为 `ToolChoice { mode, name, namespace, extensions }`；`auto`/`none`/`required`/`named` 跨四协议双向映射，Anthropic 与 Gemini 无法统一表示的附加字段保留在扩展中并可回写，Responses 命名空间与 Chat 标量扩展丢失时产出显式 `DroppedOnEncode` 诊断；跨四协议 roundtrip、扩展保真、命名空间诊断与零拷贝断言已覆盖。
- `response_format` 控制字段归一化已落地：新增表驱动 `response_format` 操作与协议 wire 形态（Chat `response_format`、Responses `text.format`、Gemini `generationConfig.responseMimeType` / `responseSchema`），在 IR 中统一 `Text`/`JsonObject`/`JsonSchema`/`Other` 并保留各协议未知扩展；Responses `text.verbosity` 与 `format` 合并回写不丢字段，Chat 内层/外层 json_schema 扩展分别保留，Gemini 无法承载 name/description/strict/extensions 时产出显式 `DroppedOnEncode` 诊断，Anthropic 不支持 response_format 时继续显式诊断；跨协议 roundtrip、schema 映射、扩展保真与零拷贝断言已覆盖。
- `reasoning_config` 控制字段归一化已落地：新增表驱动 `reasoning` 操作与四协议形态（Responses `reasoning` 对象、Chat `reasoning_effort`、Anthropic `thinking` + `output_config.effort`、Gemini `generationConfig.thinkingConfig`），统一映射 `effort` 与 `max_tokens` 预算，保留各协议 thinkingConfig 未知扩展；Anthropic effort 沿用 `none/minimal/low -> low` 兼容投影，Gemini `thinkingLevel` 大小写归一；Chat/Responses 无法承载预算或 summary 时产出显式 `DroppedOnEncode` 诊断，Gemini thinking budget 可双向映射 Anthropic `budget_tokens` 与 Gemini `thinkingBudget`；跨四协议 effort 投影、预算映射、扩展保真与诊断测试已覆盖。同步删除了已被 `reasoning` 与 `tool_choice` 操作取代的 `reasoning_config` / `tool_choice` 子节点表、NodeKind 与分发死代码，避免死表残留。下一步继续生产路径切换与旧 codec 删除。
- 生产切换首片已落盘：`routecodex-v3-runtime` 新增对 `routecodex-v3-protocol-ir` 的依赖和 `hub_v1/protocol_ir_bridge.rs` 临时桥，OpenAI Chat 客户端请求 inbound（`req_inbound_02_normalized.rs`）已从旧 `stage_tables` identity/stage 投影切换到统一 `ProtocolIrEngine` 的 decode/encode（保留未知字段与控制字段，畸形字段类型继续交由既有 outbound typed validation 报错）；`v3.unified_protocol_ir` 治理条目切换为 `active_runtime_chat_inbound_switch`，runtime lib 全量测试与 architecture CI 已验证通过。下一步按协议继续切换响应/Anthropic/Responses/Gemini 并删除旧表。
- 生产切换首片修正：IR `CanonicalRequest.stream` 改为 `Option<bool>`，保留显式 `false` 与字段缺席的 wire 差异，修复 Chat 请求经桥回写时丢失 `stream:false` 导致协议矩阵失败的问题；同时 `Message.content_was_null` 保留 Chat assistant 工具调用历史的显式 `content:null`（仅 Chat 编码回写 null，跨协议编码不注入 null），修复 Chat 同协议历史 verbatim 与字段对等集成测试；protocol-ir、runtime lib 与 Chat 集成测试通过，协议矩阵 36/36 已通过。
- 生产切换第二片已落盘：Responses provider 响应 inbound 归一化（`resp_inbound_02_normalized.rs`）从旧 `stage_tables` identity/stage 投影切换到统一桥的 Responses response decode/encode，identity 语义保持原 Arc payload 不替换；bridge 抽象 `ProtocolIrJsonRoundtrip` 委托共享 `normalize_v3_json_via_protocol_ir` 以避免请求/响应桥重复，runtime lib 全量测试通过。
- 第二片回归修正：IR `CanonicalResponse` 新增 `items_present`，保留源 wire 显式空 `output:[]`（典型为 Anthropic refusal 投影后的 `status=incomplete` + `incomplete_details` 响应），修复空输出数组被丢失导致 refusal 被误判失败并触发重选的问题；新增 Responses 空 output 与 incomplete/stop_details 保真回归测试。
- 第二片回归修正二：IR `CanonicalResponse` 新增 `status_present`，响应 decode 缺失 status 时不在 encode 合成默认 `completed`，继续交由下游 Response Chat Process 报 `MissingStatus`；新增缺失 status 往返回归测试。
- 生产切换第三片已落盘：Responses SSE completed 事件内嵌响应投影（`responses_relay_runtime.rs::project_v3_responses_client_completed_response`）从旧 `stage_tables` ResponseOutbound 切换到统一桥 Responses response decode/encode，仅保留前置 output_done_items 投影并交由统一引擎规范化；本地 runtime lib、Responses 字段对等与 Anthropic wire 集成测试通过。
- 生产切换第四片已落盘：Gemini 客户端请求 inbound 最终 canonical Chat 组装（`gemini_request_normalization.rs`）不再调用 `request_inbound_stage_map` 的旧 `stage_tables` 路径，按已登记字段直接构造 `model`/`messages`/`tools`/`tool_choice`/generation/extension；本地 runtime lib、Gemini relay 25 个与 Gemini codec characterization 测试通过，待后续将转换本身并入统一引擎。
- 生产切换第五片已落盘：Responses 客户端请求 inbound 最终 canonical Chat 组装（`responses_openai_codec.rs::build_v3_chat_canonical_request_from_responses_semantic`）移除旧 `request_inbound_stage_map` 的 `stage_tables` 驱动，按已登记 drop/copy/rename/context 顺序直接构造 payload，保持 request_extension、top_logprobs/logprobs、reasoning_fields 与工具覆盖语义；本地 runtime lib、Responses 请求顺序契约与字段对等集成测试通过。
- 生产切换第六片已落盘：Responses 语义链路中 OpenAI Chat provider 响应到 Responses provider response 的最终组装（`responses_openai_chat_conversion.rs::build_v3_responses_provider_response_from_openai_chat_payload`）移除旧 response_inbound `stage_tables`，直接按已登记字段构造 id/object/model/created_at/status/output/output_text/incomplete_details/usage；本地 runtime lib、Responses 字段对等 14 个与 OpenAI Chat relay 47 个集成测试通过。
- 生产切换第七片已落盘：Responses provider 请求出站标准组装（`request_outbound_format.rs::build_v3_openai_responses_request_from_projected_chat_canonical`）移除旧 request_outbound `stage_tables`，改为按已登记 copy 字段表与 input 投影直接构造 provider 请求；本地 runtime lib、Responses 字段对等 14 个与 OpenAI Chat relay 47 个集成测试通过。
- 生产切换第八片已落盘：OpenAI Chat 客户端响应出站组装（`openai_chat_codec.rs::project_v3_openai_chat_client_response_with_source_terminal`）移除旧 response_outbound `stage_tables`，直接构造 id/object/model/choices/usage 信封；本地 runtime lib、Responses 字段对等 14 个与 OpenAI Chat relay 47 个集成测试通过。
- 生产切换第九片已落盘：Anthropic 客户端响应出站组装（`anthropic_relay_runtime_codec.rs::project_v3_responses_json_as_anthropic_message`）移除旧 response_outbound `stage_tables`，直接按登记字段构造 message/role/id/model/stop_reason/stop_details/stop_sequence/content/usage 信封并保留未知字段；本地 runtime lib、Anthropic relay 20 个、Anthropic provider wire 10 个与 Anthropic codec characterization 2 个测试通过。
- 生产切换第十片已落盘：Anthropic 客户端请求入站最终组装（`anthropic_codec.rs::encode_v3_anthropic_request_as_responses_semantic`）移除旧 request_inbound `stage_tables`，直接按登记字段构造 model/instructions/input/tools/tool_choice/reasoning 映射/扩展与 max_output_tokens/stop 缺省别名，并始终写入规范化 stream 布尔；本地 runtime lib 404 个、Anthropic relay 20 个、请求顺序契约 1 个、Anthropic provider wire 10 个与 codec characterization 2 个测试通过。
- 生产切换第十一片已落盘：Anthropic provider 请求出站组装（`anthropic_codec.rs::encode_v3_responses_semantic_as_anthropic_request_with_drops`）移除旧 request_outbound `stage_tables`，直接按登记顺序构造 model/system/messages/tools/tool_choice/thinking/context_management/output_config/采样参数/metadata 与 max_tokens/stop_sequences 别名，并保留 gemini_native_fields 扩展；本地 runtime lib 404 个、Anthropic relay 20 个、请求顺序契约 1 个、provider wire 10 个、GLM Anthropic compat 1 个与 codec characterization 2 个测试通过。
- 生产切换第十二片已落盘：Anthropic provider 响应入站归一化（`anthropic_codec.rs::project_v3_anthropic_message_as_responses_response_with_context`）移除旧 response_inbound `stage_tables`，直接按登记字段构造 object/id/status/output/model/usage/incomplete_details/stop_sequence/stop_details/metadata/response_extension，并保留未知字段与 stop_sequence 丢弃记录；本地 runtime lib 404 个、Anthropic relay 20 个、Anthropic provider wire 10 个、Responses relay Anthropic wire 20 个与 codec characterization 2 个测试通过。
- 生产切换第十三片已落盘：Gemini provider 响应入站归一化与 Gemini 客户端响应出站组装（`gemini_responses_codec.rs::project_gemini_response` 与 `project_responses_to_gemini_client`）移除旧 response inbound/outbound `stage_tables`，直接构造 response/status/output/gemini_candidate_outcomes/usage 与 candidates/usageMetadata/responseId 信封并保留未知字段；本地 runtime lib 404 个、Gemini relay 25 个与 Gemini codec characterization 3 个测试通过。
- 生产切换第十四片已落盘：运行时最后三处旧 stage 驱动全部移除——OpenAI Chat 请求出站 post-projection 归一化直接完成 `max_output_tokens` 到 `max_completion_tokens` 的缺省重命名与 `reasoning_effort` 提升；请求处理直接完成 `max_tokens`/`max_output_tokens` 到 `max_completion_tokens` 的缺省别名；删除仅测试可见且无调用方的旧 ResponseProcess 辅助函数。`routecodex-v3-runtime/src` 生产路径已零 `stage_tables` 引用，同时删除因此失去调用的 `V3HubEntryProtocol::protocol_name` 死方法；本地 runtime lib 404 个、OpenAI Chat relay 47 个、Responses 字段对等 14 个、Gemini relay 25 个与 Anthropic relay 20 个测试通过。
- 生产切换第十五片已落盘：在运行时无调用方后物理删除旧 `routecodex-v3-protocols/src/stage_tables.rs`（六阶段执行引擎与测试）与六张 `*_stage_map.json`，并从 `lib.rs`、`protocol_tables.rs` 移除导出；协议值/字段查表层保留用于纯查找。`v3.protocol_tables` 与 `v3.unified_protocol_ir` 治理作用域同步收口到“旧 stage 引擎已删除、运行时零引用”。
- 生产切换第十六片已落盘：`protocol_tables.rs` 从 JSON 装载/校验基础设施收敛为只读静态查表（`finish_reason`/`role`/`part_type`/`tool_choice`/`provider_response_event`/`field` 与 Responses item 扩展字段对），查询继续走 `table_fsm` 且外部 API 不变；物理删除整个 `v3/crates/routecodex-v3-runtime/tables/`（8 张旧映射 JSON 与 schema）并删除已无调用方的 `usage_map`/`request_field_map` 查表分支，同步收口 CI scope 跨包表扫描与架构治理路径引用。
- 生产切换第十七片已落盘：物理删除 `routecodex-v3-protocols/src/protocol_tables.rs` 及其 crate 导出，将剩余静态协议别名查表迁入统一 `routecodex-v3-protocol-ir::protocol_maps`（不引入 `table_fsm` 依赖，顺序只读查询）；runtime 只保留兼容重导出别名，协议治理归属改到 protocol-ir，CI scope 与红测夹具路径同步更新。
- 生产切换第十八片已落盘：runtime 全部 `protocol_tables` 引用迁到 `protocol_maps` 并删除兼容重导出别名，runtime 源码零 `protocol_tables` 残留；治理作用域同步改为零引用。
- 生产切换第十九片已落盘：Gemini 客户端响应出站主投影整体迁入 `routecodex-v3-protocol-ir::gemini_client_response`，runtime `project_responses_to_gemini_client` 仅保留委托调用并物理删除旧 264 行转换实现；保留多 candidate 关联、`gemini_candidate_outcomes`、usage Chat 别名优先级、未知字段、原始 tool arguments 与 Gemini/non-Gemini identity 规则，Gemini codec 9 个单测与 Gemini relay 25 个集成测试全绿。
- 生产切换第二十片已落盘：Gemini provider 响应入站 canonical 组装整体迁入 `routecodex-v3-protocol-ir::gemini_response_inbound`，runtime `project_gemini_response` 仅保留 terminal 分类并委托调用，旧 130 行输出/usage/id/candidate 组装实现物理删除；保留 candidate outcome 位置关联、usage 映射、未知字段与多 candidate 终态规则，Gemini codec 9 个单测、Gemini relay 25 个集成测试与 runtime lib 404 个测试全绿。
- 生产切换第二十一片已落盘：Gemini 客户端请求入站 canonical Chat 归一化整体迁入 `routecodex-v3-protocol-ir::gemini_request_inbound`，runtime `gemini_request_normalization.rs` 改为一行动态委托导出并物理删除旧约 1040 行实现；保留 role/part/tool_choice/generation/thinking 映射、native residual 记录与未知字段无损保存，runtime lib 404、Gemini relay 25 与 relay 请求语义 14 个测试全绿。
- 生产切换第二十二片已落盘：Gemini 请求出站 wire 投影整体迁入 `routecodex-v3-protocol-ir::gemini_request_outbound`，runtime `request_outbound_gemini.rs` 收敛为 47 行 drop 映射适配器并物理删除旧 1413 行转换实现；`project_gemini_store_to_wire` 同步改为委托 protocol-ir 共享投影，runtime 策略芯片删除已无调用方的 Gemini 专用角色/工具选择/字段/推理表、谓词、冷表字段与测试；protocol-ir 增配纯工具身份表 crate `provider-compat-core`（不引入 runtime/provider 传输生命周期依赖），并把 `json_path_child`、Anthropic 原生搜索工具判定与跨协议原生搜索声明省略下沉为 `protocol-ir::outbound_projection` 共享算子供 runtime 复用。protocol-ir 全量测试、runtime lib 35 个 Gemini 测试、Gemini relay 25、Gemini codec characterization 3 与 relay 请求语义 14 个测试全绿；protocol-ir 生产 LOC 预算更新为 14625（runtime 实测降至 72627）。
- 生产切换第二十三片已落盘：Responses 输入项转换整体迁入 `routecodex-v3-protocol-ir::responses_input_items`，runtime 物理删除 `request_outbound_responses_items.rs`（397 行）与仅剩该处调用的 `request_outbound_tool_id.rs`（42 行），`request_outbound_format.rs` 改为直接引用 protocol-ir；`provider_function_name` 与 `compact_tool_id` 下沉为 `protocol-ir::outbound_projection` 共享命名算子，runtime `request_outbound_mcp_names` 仅保留重导出。保留 Chat content 角色化 part 类型映射、function/custom/tool-search 工具调用与结果投影、item id 哈希碰撞保护、opaque thought signature 与 Responses extension 字段保守透传；protocol-ir 全量测试、runtime lib 404、Responses 字段对等 14、OpenAI Chat relay 47、Gemini relay 25、Anthropic relay 20 与请求语义 14 个测试全绿，AppSDK reuse clean，protocol-ir 生产 LOC 预算更新为 15066。
- 生产切换第二十四片已落盘：Responses 请求出站 canonical 投影与 input 构建整体迁入 `routecodex-v3-protocol-ir::responses_request_outbound`，覆盖 copy 字段投影、system instructions 提升/合并、非 assistant content part 规范化、target token/logprob 字段归一化、Chat message 到 Responses input 构建、reasoning 恢复与顺序恢复；runtime `request_outbound_format.rs` 仅保留 drop 收集与 reasoning 禁止校验 wrapper，`resp_chat_process_03_refill.rs` 直接调用 protocol-ir，responses extension 常量下沉后由 runtime codec 重导出；system/non-assistant/tool-result 角色谓词下沉到 `protocol-ir::outbound_projection` 供 Gemini 与 Responses 转换共享。protocol-ir 全量测试与 runtime lib 404 个测试通过，protocol-ir 生产 LOC 预算更新为 15495。
- 生产切换第二十五片已落盘：provider 工具声明与丢弃投影整体迁入 `routecodex-v3-protocol-ir::request_outbound_tool_projection`，覆盖 tool_search output / additional_tools 提升、Responses custom tool → function schema、OpenAI Chat provider tools 刷新优先级与 namespace/custom/tool_search 规范化、搜索声明省略和 drop 记录；runtime 物理删除 `request_outbound_builtin_tool_projection.rs`（598 行），`request_outbound_format.rs` 仅保留 runtime drop 类型适配，runtime 策略芯片同步删除因此失去调用方的搜索/tool_choice/工具类型/保留字段表、枚举、谓词与冷表字段；这些声明表统一下沉到 `protocol-ir::outbound_projection` 供跨协议投影共享。protocol-ir 全量测试与 runtime lib 404 个测试通过，protocol-ir 生产 LOC 预算更新为 16148。
- 生产切换第二十六片已落盘：Responses 请求 `routecodex_chat_extension`、`responses_request`、`text.format` 与 reasoning 扩展投影整体迁入 `routecodex-v3-protocol-ir::request_outbound_chat_extension`，runtime `request_outbound_format.rs` 只保留 drop 类型适配 wrapper 并物理删除旧约 400 行转换实现；Responses `text.format` 分类表与 `classify_responses_text_format` 下沉到 `protocol-ir::outbound_projection` 共享，runtime 策略芯片删除已无调用方的 format 分类表、枚举、冷表字段、函数与单测，`hub_v1.rs` 移除旧重导出。protocol-ir 全量测试、runtime lib 403 个、Responses 字段对等 14、请求顺序 1、OpenAI Chat relay 47、Gemini relay 25、Anthropic relay 20 与请求语义 14 个测试全绿；protocol-ir 生产 LOC 预算更新为 16576。
- 生产切换第二十七片已落盘：Responses 客户端请求入站 canonical Chat 转换整体迁入 `routecodex-v3-protocol-ir::responses_request_inbound`，覆盖 input/instructions/tool 声明合并、message/output_text/reasoning/function_call/tool_result/tool_search/agent_message/compaction 输入项分类与转换、工具调用相邻性合并、reasoning 与 Anthropic block 关联保留、Codex 整数工具 schema 归一化，以及 `chat_extension_merge`、`tool_output` 两个子模块；runtime `responses_openai_codec.rs` 物理收缩为 27 行兼容 facade，删除两个 runtime 子模块文件，原约 2210 行实现整体迁出。protocol-ir 全量测试、runtime lib 401 个、Responses 字段对等 14、请求顺序 1、OpenAI Chat relay 47、Gemini relay 25、Anthropic relay 20 与请求语义 14 个测试全绿；protocol-ir 生产 LOC 预算更新为 18717。
- 生产切换第二十八片已落盘：请求出站支撑投影迁入 protocol-ir，`protocol-ir::request_outbound_mcp_names` 接管 namespace/MCP 工具名恢复与投影，`protocol-ir::request_outbound_metadata` 接管 client metadata、metadata 校验、reasoning summary/effort/context policy 与注册 client metadata 键表；`outbound_projection` 接管 OpenAI Chat 内容 part 归一化与不可表示 tool_call 扩展路径计算；runtime 四个支撑文件收缩为兼容重导出/薄 wrapper，物理删除 `signature_target_projection.rs`（42 行）和 `request_outbound_openai_chat_content_part.rs`（44 行），三条 client metadata 单测迁入 protocol-ir。protocol-ir 全量测试、runtime lib 398 个与 Responses/Chat/Gemini/Anthropic relay 和请求语义集成测试全绿；protocol-ir 生产 LOC 预算更新为 19169。
- 生产切换第二十九片已落盘：Canonical usage 归一化与 OpenAI Chat provider 响应到 Responses 客户端响应的转换整体迁入 protocol-ir；`protocol-ir::usage_normalization` 接管缓存拆分、usage 字段读取、Chat/Responses/Anthropic 三协议 usage 投影及全部 12 个单测，`protocol-ir::responses_response_inbound` 接管 Chat choices/tool_call/custom_tool/namespace/reasoning 到 Responses output item 的投影与终态状态映射；runtime `usage_normalization.rs` 与 `responses_openai_chat_conversion.rs` 收缩为兼容重导出/错误映射 facade。protocol-ir 全量测试、runtime lib 386 个与 Responses/Chat/Gemini/Anthropic relay 和请求语义集成测试全绿；protocol-ir 生产 LOC 预算更新为 20050。
- 生产切换第三十片已落盘：OpenAI Chat 客户端响应出站投影（Responses canonical response -> `chat.completion` envelope、choices/message/tool_calls/reasoning/refusal/finish_reason 映射）整体迁入 `routecodex-v3-protocol-ir::openai_chat_response_outbound`，runtime `openai_chat_codec.rs` 改为兼容重导出并物理删除旧约 214 行实现及 `OPENAI_CHAT_FINISH_REASON_ALIASES`/`OPENAI_CHAT_TOOL_IDENTITY_FIELDS` 本地表；删除 runtime 侧因迁移失去调用的 `responses_openai_chat_conversion` 推理投影 facade、`responses_openai_codec` 与 `responses_relay_runtime` 死重导出。protocol-ir 全量测试、runtime lib 386 个、OpenAI Chat relay 47 个与 Responses 字段对等 14 个测试全绿；protocol-ir 生产 LOC 预算更新为 20278。
- 生产切换第三十一片已落盘：删除已全部迁入 protocol-ir 的 runtime 旧 facade 文件 `responses_openai_codec.rs`、`responses_openai_chat_conversion.rs`、`gemini_request_normalization.rs`、`client_metadata_projection.rs`、`request_outbound_mcp_names.rs`、`request_outbound_metadata.rs`、`usage_normalization.rs`，以及仅测试可见的 `V3HubProviderWireProtocol::protocol_name` 死方法；所有调用方改为直接引用 `routecodex_v3_protocol_ir` 的对应模块，`hub_v1.rs` 删除七个旧 `#[path]` 模块声明并保留必要的 `pub use` 命名空间兼容。全工作区 all-targets 编译零警告，protocol-ir 全量、runtime lib 386、Responses 字段对等 14、Responses 请求顺序 1、OpenAI Chat relay 47、Gemini relay 25、Anthropic relay 20 与请求语义 14 个测试全绿；appsdk verify、P0 guard、contract drift 与 LOC 预算门禁通过（总生产 LOC 197649，runtime 累计 -8487）。下一步进入 SSE 流式整体转换。

## 8. SSE 流式统一迁移（2026-12-29）

### 8.1 现状审计

旧 SSE 转换栈仍由多套实现并行组成：

- `routecodex-v3-protocols/src/sse_trees/`：Responses/OpenAI Chat/Anthropic 三棵手写语义树与 reducer（约 3.8k 行），另有 `openai_chat_delta_policy`、`anthropic_stopped_delta_policy`、`sse_terminal_fsm` 与 `sse_table_engine`。
- `routecodex-v3-protocol-ir::provider_sse_json_codec` 负责 provider SSE JSON 解析/归一化与 keepalive 判定；runtime `hub_v1/sse_trees/provider_sse_json_codec` 只保留协议枚举转换、Responses 输出 probe、消息 fallback 输出探测与观测/finish_reason glue；`stream_transducer` 负责 SSE 帧解码、keepalive 过滤与同 wire 投影。
- `routecodex-v3-runtime/src/kernel/` 与 `hub_v1/codecs/`：Direct SSE consumers/collapse 与 Relay provider stream materialization 直接依赖旧树、reducer 和 hook 投影。

`routecodex-v3-protocol-ir` 已有 `stream_event` 表与 `decode_stream_event` / `encode_stream_event` 引擎能力，但生产路径零调用；且当前流事件模型是单事件、单 choice/单 part 形态，缺少完整流生命周期与多 choice/candidate/tool-call 索引语义，不能直接切换生产。

### 8.2 目标链路与不变量

统一链路：

1. Runtime SSE transport 保持字节分帧、UTF-8/SSE 校验、keepalive 过滤与完整 attempt 缓冲。
2. 每个 provider SSE 事件经过 `ProtocolIrEngine::decode_stream_event` 转为 `CanonicalStreamEvent`；未知事件保留为 Extension。
3. 协议中立的 `StreamAccumulator` 将 canonical 事件折叠为 `CanonicalResponse`（文本/reasoning/tool-call/item/usage/终态/扩展）。
4. 客户端流式投影优先由协议表从 canonical 事件或 canonical 响应编码，hook 只做业务字段重写，不拥有控制流、路由与健康状态。

不变量：

- 保留完整 attempt 缓冲，不做窗口半帧投影，不向客户端透传内部错误。
- 未知字段与扩展在 decode/encode 与 accumulator 中无损保留。
- 同 wire 且无真实改写时继续共享原始 Bytes，不因统一引擎引入额外整树复制。
- 旧路径只有在对应协议的请求流/响应流/中间语义 100% 对等且回归通过后，才物理删除。

### 8.3 分片计划

1. **SSE 流式累加器基础片**（本片）：在 `routecodex-v3-protocol-ir::stream_accumulator` 落地协议中立 `StreamAccumulator`，消费统一引擎输出的 `CanonicalStreamEvent` 并生成 `CanonicalResponse`，覆盖增量文本、reasoning、tool call 参数拼接、item 生命周期、usage 合并、终态与错误；补齐引擎解码→累加器集成测试。
2. **流事件模型与表能力补齐片**：扩展 `stream_event` 表/模型以覆盖多 choice/candidate/part、Chat tool_call 索引与 choice 索引分离、Anthropic `message_start`/`message_delta` 生命周期元数据与 block 停止策略、Responses item 增量与扩展保真；为四协议补全流式 fixture 与 roundtrip/零拷贝断言。
3. **协议逐个切换片**：按 Anthropic → Gemini → OpenAI Chat → Responses 顺序，把 provider stream materialization 与客户端 SSE 投影切到 protocol-ir；每切完一个协议即删除对应旧 SSE tree/reducer/策略与死导出，并跑该协议 relay/direct/集成回归。
4. **旧 SSE 栈收口片**：全部协议切换并验证后，删除剩余 `sse_tables`/手写 SSE codec/分类器与兼容 facade，更新架构 map 与预算，最终只保留统一引擎与协议表驱动实现。

### 8.4 已落地进度：Anthropic 第一协议片（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::anthropic_stream`：保留 `V3AnthropicSseReducerState` / `V3AnthropicSseTreeError` API 与全部兼容语义（stopped-block delta、signature/thinking 兼容块、未知字段扩展保留、usage 合并、错误终态）；事件分类改为经 `ProtocolIrEngine::decode_stream_event(ProtocolId::Anthropic, ...)`，未匹配时回退事件类型表；关联 `ProtocolRegistry`/`HookRegistry` 进程内单例加载。
- 新增 `routecodex-v3-protocol-ir::anthropic_chat_stream`：Anthropic provider SSE -> OpenAI Chat 客户端 SSE 增量转导器；同样经统一引擎分类，接管原 runtime `V3OpenAiChatAnthropicSseTransducer` 的 chat chunk、tool_use、reasoning_content、finish_reason 表映射与 usage 投影，删除始终为 `false` 的 `local_web_search` 死分支及 web_search 工具名死表。
- 生产切换完成：
  1. `responses_relay_runtime/provider_stream_materialization.rs` 改为直接引用 `routecodex_v3_protocol_ir::anthropic_stream`；
  2. `openai_chat_relay_runtime_sse.rs` 改为直接引用 `routecodex_v3_protocol_ir::anthropic_chat_stream::V3OpenAiChatAnthropicSseTransducer`，`openai_chat_codec.rs` 物理删除旧 387 行转导器实现与死 helper；
  3. 物理删除 `routecodex-v3-protocols/src/sse_trees/anthropic_sse_tree.rs`（1173 行）与 `anthropic_stopped_delta_policy.rs`（215 行），`hub_v1.rs` 与 `sse_trees/mod.rs` 删除对应声明/重导出；stopped-delta 判定改为 `protocol-ir::anthropic_stopped_delta` 的纯函数直调决策表（不再包一层无意义的单芯片壳，并删除已失去电路的 registry 行）；
  4. 从 `sse_terminal_fsm.rs` 删除已无生产调用方的 `V3UpstreamSseProtocol::Anthropic` 变体、Anthropic 专用 guard 分支与 Anthropic 单测。
- 验证：`cargo check --workspace --all-targets` 零错误零警告；protocol-ir 全量（含 `anthropic_stream` 14 项）、protocols 全量 26 项、runtime lib 386 项、Anthropic relay 20、Responses 字段对等 14、OpenAI Chat relay 47、Chat codec characterization 3、Anthropic provider wire 10、Responses Anthropic provider wire 20、hub relay 请求/响应语义 14/13 等全部通过。
- 预算与收益：`routecodex-v3-protocol-ir` 预算更新为 22167；全库生产 LOC 从基线 198666 降至 198072（净减 594 行），runtime 累计 -8873、protocols 累计 -2339。剩余旧 SSE 栈（OpenAI Chat / Responses / Gemini 及运行时分类器）按第 8.3 节继续逐个协议迁移与删除。

### 8.5 已落地进度：Gemini 分类片与共享 Provider SSE 结果层（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::provider_sse_outcome`：统一 `ProviderSseFrameOutcome`、provider SSE 错误对象投影与 `has_non_empty_string` 判定，runtime `provider_sse_json_codec` 改为重导出/委托，不再保留重复枚举和 helper。
- 新增 `routecodex-v3-protocol-ir::gemini_stream` 与 `provider_sse_classifier`：Gemini、Anthropic、OpenAI Chat 三类 provider SSE 帧分类器下沉到 protocol-ir，由 runtime `provider_sse_json_codec` 按协议表分发；保留 prompt block、finish_reason、candidate parts、Anthropic content block delta 表与错误对象语义。runtime 物理删除旧 Gemini/Anthropic/Chat 分类函数与本地 copy 常量约 240 行。
- 验证：workspace all-targets 编译零警告；protocol-ir 全量测试、Gemini 相关回归通过；`appsdk verify .` reuse clean（0 findings）；LOC 预算更新 protocol-ir 为 22513，全库 198094（相对 198666 基线净减 572 行，runtime 累计 -9197）。下一步继续 OpenAI Chat / Responses SSE 语义树迁移。

### 8.6 已落地进度：OpenAI Chat / Responses SSE 语义树迁入 protocol-ir（2026-12-29）

- 将剩余旧 `routecodex-v3-protocols/src/sse_trees/` 整体迁入 `routecodex-v3-protocol-ir/src/sse_trees/`：Responses/OpenAI Chat 语义树与投影、Chat delta 策略、SSE 表引擎、terminal FSM 和模块入口；两套 terminal 集成测试同步迁入 `protocol-ir/tests`，原 protocols 目录与依赖声明删除。
- 观测错误 sink 契约 `SseObservationErrorSink` 迁到 protocol-ir；runtime 的 `provider_responses_event_classification`、`responses_relay_types` 与 `hub_v1` 重导出改为引用 protocol-ir。
- 复用治理：Chat delta 的 pattern 判定内联为表查询闭包，语义 hook 观测错误处理抽取共享 helper，Responses 数组/带标签对象投影与 usage/error 解析做结构化去重，`appsdk verify .` reuse clean（0 findings）。
- 验证：workspace all-targets 编译零警告；protocol-ir 全量（含迁入 terminal 测试）与 protocols 全量测试通过；LOC 预算更新 protocol-ir 为 26106，全库预算门禁通过。下一步继续用统一 `StreamAccumulator`/协议表替换旧语义树内部 reducer，实现真正净删。

### 8.7 已落地进度：删除独立 protocols crate，协议实现单 crate 收口（2026-12-29）

- 将 `routecodex-v3-protocols` 的剩余全部职责（`tool_markup`、`sse_object_pipeline`、`projection_drop_log`、`chip_registry`）迁入 `routecodex-v3-protocol-ir`，从 workspace、runtime 依赖和架构 registry 删除独立 protocols crate；runtime 的协议能力引用改为直接指向 protocol-ir。
- 复用治理顺带消融：删除 tool_markup 两个重复的 `#[compile_chips]` 壳层电路（alternate-value / message-association）与对应 registry 行，改为纯函数直调共享 `@table:decisions`，消除 49 条迁移后 reuse finding；把 runtime 重复的 `relay_declared_parameter_kinds` 合并到 protocol-ir `declared_parameter_kinds`，`known_message_item`/`known_text_part` 共享字段校验与类型化对象 helper。
- 验证：workspace all-targets 编译零警告；protocol-ir 全量 67 项与 runtime lib 386 项测试通过；`appsdk verify .` reuse clean；P0 guard、contract drift、chip netlist（circuits 25/chips 64/errors 0）、LOC 预算与 `verify:v3-architecture-ci` 21/21 通过；CI scope 测试与架构 map/wiki/caller-flow 同步更新。
- 预算与收益：总生产 LOC 降至 197952（相对基线净减 714 行），protocol-ir 预算 30387，独立 protocols crate 从 workspace 与依赖图物理移除。

### 8.8 已落地进度：Responses provider SSE 分类迁入 protocol-ir（2026-12-29）

- 将 runtime `provider_responses_event_classification.rs` 整体迁入 `routecodex-v3-protocol-ir/src/provider_responses_classifier.rs`，Responses provider 事件规则、terminal 分类、错误投影与跨协议 Anthropic 事件识别由 protocol-ir 统一拥有；runtime 的 `provider_sse_json_codec` 仅保留 JSON 归一化、keepalive 与 runtime observation glue。
- 通过 `ResponsesProviderSseContentProbe` 将 runtime 特有的 message fallback 可交付内容探测隔离为单点 probe；keepalive 事件类型表与判定收敛到 protocol-ir 并供 runtime 直接重导出，并用共享 `enabled_key` 消融与 admin/keepalive 的重复模式。
- 验证：workspace all-targets 编译零警告；`appsdk verify .` reuse clean；protocol-ir 全量（含迁入分类单测）与 runtime lib 测试通过；P0/drift/chip/LOC 与 `verify:v3-architecture-ci` 通过。protocol-ir LOC 预算更新为 30766，总 LOC 197978（相对基线净减 688 行），runtime 生产代码累计净减 9570 行。

### 8.9 已落地进度：provider SSE JSON 归一化与 keepalive 迁入 protocol-ir（2026-12-29）

- 将 runtime `provider_sse_json_codec` 中的纯协议逻辑整体迁入 `routecodex-v3-protocol-ir::provider_sse_json_codec`：provider SSE 多行 data 聚合、JSON 解析与控制字符兼容、Responses function_call arguments 归一化、keepalive 文本/事件名/候选帧判定与协议分类表；新增协议中立 `ProviderSseProtocol` 与 `ProviderSseCodecProbe`，runtime 只保留 `V3HubProviderWireProtocol` 到中立协议的映射 wrapper、Responses 输出内容 probe、消息 fallback 输出探测与观测/finish_reason glue。
- 复用治理：在 `routecodex-v3-fsm` 新增 `lookup_ascii_lowercase` / `enabled_key_ascii_lowercase` 共享 wire key 归一化查表 helper，同时收敛 admin capability alias 解析与 protocol-ir keepalive token 判定，消除迁移后 reuse finding。
- 验证：workspace 相关 crate 编译零警告；`appsdk verify .` reuse clean（0 findings）；protocol-ir 全量测试与 runtime lib 测试通过；P0 guard、contract drift、chip netlist、LOC 预算与 `verify:v3-architecture-ci` 21/21 通过。
- 预算与收益：protocol-ir LOC 预算更新为 31288，fsm 预算更新为 865；全库生产 LOC 198080（相对 198666 基线净减 586 行）。下一步继续迁移 `gemini_terminal_semantics` 与旧 SSE 语义树内部 reducer/壳层，继续物理收敛 runtime 协议壳层。

### 8.10 已落地进度：Gemini terminal semantics 迁入 protocol-ir（2026-12-29）

- 将 runtime `hub_v1/codecs/gemini/gemini_terminal_semantics.rs` 整体迁入 `routecodex-v3-protocol-ir::gemini_terminal_semantics`：Gemini finishReason 表、prompt block 判定、候选终止原因优先级与业务终态解释统一由 protocol-ir 拥有；runtime 该文件收敛为单行重导出，调用点保持不变。
- 验证：protocol-ir / runtime 编译通过；`appsdk verify .` reuse clean；chip netlist、P0/drift、LOC 预算与 `verify:v3-architecture-ci` 21/21 通过。protocol-ir LOC 预算更新为 31481，全库生产 LOC 198082。

### 8.11 已落地进度：客户端与 Provider 错误彻底解耦（2026-12-29）

- 移除 Provider 终态原始错误向客户端的投影：`ws_frames.rs` 不再生成 Provider HTTP 错误响应或 SSE error sidecar，真实 Provider 错误只保留为内部 typed evidence 与诊断；未提交或非流式耗尽通过 `abort_current_connection_without_response` 中止连接，不写 HTTP 状态、错误体或伪造成功。
- 已提交 `200 text/event-stream` 的 SSE 通道且未交付业务帧时，统一在错误终态投影一条客户端协议原生中性通用 `server_error` 事件（消息固定 `upstream response unavailable`，不携带 Provider 状态、body、请求 ID、路由、冷却、重试、健康或诊断信息），随后 clean EOF；业务帧提交后只检测性结束，不注入错误帧。
- `routecodex-v3-sse::commit_fsm` 将非成功 guard 统一为 `NonSuccess` 并映射 `EmitGenericServerErrorAndFinish`；`client_sse_transport.rs` 移除 Provider terminal sidecar 分支，按提交态协议生成中性 generic 终态；WebSocket Provider terminal 错误帧路径同步移除。
- 同步更新 `.appsdk/requirements.json` 的 `routecodex-client-provider-error-decoupling` v11 与 `routecodex-precool-observation-and-healthy-alternative` v10、`docs/agent-routing/15-transparent-proxy-contract.md`、`docs/architecture/v3-verification-map.yml` 及 `bug0053` / `bug0054` / `client_transport_boundary_controlled` / `no_response_adjudication_blackbox` / relay controlled 回归测试。

### 8.12 已落地进度：OpenAI Chat 请求出站 JSON 转换迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::openai_chat_request_outbound`：整体拥有 Chat canonical -> OpenAI Chat provider wire 的构造、白名单字段投影、不可表示字段裁剪与丢弃记录、`instructions`/reasoning/max-token 规范化、role alias、content part 归一化、tool result 图片/文件搬移、provider tools 投影、stream usage 选项与 `tool_choice.name -> function.name` 转换。
- 角色与 part 分类表（system/tool-result 角色、`developer -> system` wire alias、tool-result 保留 part 类型）统一收敛到 `outbound_projection`，runtime `outbound_format_policy_chip` 删除失去调用方的表、谓词与冷表字段，只保留 outbound target 名称表与 transport intent 电路。
- 生产切换完成：runtime `build_v3_openai_chat_standard_request_from_chat_canonical_recording` 仅保留薄调度（调用 protocol-ir 并把 `OutboundProjectionDrop` 映射为请求作用域投影记录），`apply_openai_chat_projection` 委托 `apply_openai_chat_outbound_projection`，旧 `normalize_openai_chat_messages_payload`/extension 消费/stream usage 本地副本物理删除。
- 对等测试：新增 `protocol-ir/tests/openai_chat_request_outbound.rs` 8 项，覆盖缺失 messages fail-fast、instructions 合并/插入、reasoning/max token 规范化、role alias 与 content part 归一化、chat extension/gemini residual 消费与合成 tool text 压缩、tool result 媒体搬移、不可表示字段与 native search item 丢弃记录、provider tools/stream_options/tool_choice 投影、reasoning policy 与 client metadata 投影。
- 验证：`cargo check --workspace --all-targets`、protocol-ir 全量测试、runtime 相关测试与 `verify:v3-architecture-ci` 通过；未改动 Anthropic 转换文件，未安装或重启运行态。

### 8.13 已落地进度：Responses 客户端响应出站迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::responses_response_outbound`：由 protocol-ir 拥有 Responses 客户端响应 JSON body 投影与 response id 剥离（`project_v3_responses_client_json_body` / `strip_v3_response_id_from_json_body`）、`output_item.done`/terminal item 投影与 legacy `output_text` -> assistant `message` 包裹、completed response 经内嵌 registry/engine roundtrip 规范化、terminal usage 物化，以及 progress/terminal SSE 客户端帧构造（`response.created`/`response.in_progress` 快照、reasoning/message/function_call 进度帧表、`response.output_item.done` 与 `response.failed`/`response.incomplete`/`response.in_progress`/`response.completed` 终态帧）；Responses client message part 决策表同步迁入并复用 `routecodex-v3-fsm` 共享布尔 PLA 算子 `eval_slice_flag_pla`。
- 复用治理：protocol-ir 内嵌 registry/hooks 单例收敛为 `registry::embedded_protocol_ir`，`anthropic_stream` 与 Responses completed response 归一化共用同一生命周期，避免重复加载实现。
- runtime `responses_relay_runtime.rs` 仅保留薄调度：`project_v3_responses_relay_client_body` 按 transport intent 委派 protocol-ir JSON/SSE 投影，runtime 只负责 `ResponseStage::Frame` 故障注入 wrapper 与 `V3CommittedClientSseBuilder` attempt budget 帧提交/terminal seal；`project_v3_responses_client_completed_response` 与 `materialize_v3_responses_terminal_usage` 收敛为重导出，`protocol_helpers` 的 response id strip 收敛为 protocol-ir 重导出；行为、帧序与错误语义保持不变。
- 映射与验证：更新 `v3-mainline-call-map.yml` 中 completed response 投影的 callee owner 路径、`v3-function-map.yml` 的 unified protocol IR owner scope、`v3-production-loc-budget.json` 与生成的 mainline caller-flow wiki。新增 protocol-ir 对等集成测试 14 项；protocol-ir 全量、runtime lib 378 项、hub relay closeout/response semantics/field parity/H1 contract/Responses Anthropic wire 集成测试、`appsdk verify .`（reuse clean）、P0 guard、contract drift 与 `verify:v3-architecture-ci` 21/21 全绿。
- 预算与收益：protocol-ir 生产 LOC 预算更新为 32603；全库生产 LOC 197742（相对 198666 基线净减 924 行），runtime 生产 LOC 64491（相对预算基线累计 -11170），protocol-ir 承载协议逻辑后 runtime `responses_relay_runtime.rs` 物理净删 545 行。
### 8.14 已落地进度：Relay SSE 主链切到 ProtocolIrEngine + StreamAccumulator（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::sse_trees::relay_sse::RelaySseMainchain`：provider SSE 事件统一经 `ProtocolIrEngine::decode_stream_event` 归一化、`StreamAccumulator` 折叠、`ProtocolIrEngine::encode_stream_event` 投影；覆盖 OpenAI Chat 客户端对 OpenAI Chat / Responses / Anthropic / Gemini 四协议 provider 的跨协议客户端投影（含 Anthropic thinking/tool block 与 MiniMax usage 覆盖、Responses incomplete finish/usage、Gemini 单帧多 part/finish 拆分与延迟 usage、四协议同协议 roundtrip）。
- runtime `openai_chat_relay_runtime(_sse).rs` 的 Responses / Anthropic / Gemini 三条重复跨协议投影合并为单条 `project_cross_protocol_sse_as_openai_chat_stream`（仅保留 SSE framing、观察上报与客户端治理调度）；物理删除 runtime `V3OpenAiChatResponsesSseTransducer`、旧 Gemini 全量缓冲投影与 Responses unfold 状态机，以及 protocol-ir `anthropic_chat_stream` 旧转导器模块（净删生产代码约 1280 行）。
- Responses decode 表为缺省 `output_index` / `content_index` 补默认 0，保持弱字段 provider 帧兼容；合入 OpenAI Chat 请求出站与 Responses 响应出站片后 protocol-ir LOC 预算为 33479，全库生产 LOC 197871（相对基线净减 795 行）。
- 验证：protocol-ir 全量（含 `relay_sse` 10 项）、OpenAI Chat relay 47、Anthropic relay 20、Gemini relay、hub relay response semantics/closeout、Responses field parity 等通过；`appsdk verify .` reuse clean；module boundaries、LOC 预算、P0 guard、contract drift、chip netlist 均通过。

### 8.15 已落地进度：Anthropic JSON 全链路整体迁入 protocol-ir（2026-12-29）

- 将 runtime `hub_v1/codecs/anthropic/` 下的 Anthropic JSON 转换实现整体迁入 `routecodex-v3-protocol-ir`：`anthropic_codec.rs`（含 `anthropic_codec/` 子模块）、`anthropic_codec_tool_projection.rs`、`anthropic_request_field_projection.rs`、`anthropic_relay_runtime_codec.rs`（作为 `anthropic_response_outbound.rs`），覆盖 Anthropic 请求入站、provider 请求出站、provider 响应入站与客户端 JSON 响应出站四段链路；`tool_thinking_fields` 同步下沉为 protocol-ir 共享字段判定，runtime `resp_chat_process_03_governed.rs` 改为直接引用。
- runtime 当时仅保留两个薄兼容 facade：`anthropic_codec.rs` 把旧 `V3HubEntryProtocol`/`V3HubProviderWireProtocol` 入口校验映射到 protocol-ir 的中立校验函数并重导出；`anthropic_relay_runtime_codec.rs` 把 `V3HubProviderWireProtocol`/`V3HubTransportIntent` 映射到 `ProtocolId` + `transport_is_sse` 后调用 protocol-ir，不再拥有任何 Anthropic 转换表或组装实现（该文件已在 §8.23 物理删除）。
- 同时移除由此产生的 `hub_v1/resp_chat_process_03_governed.rs` 本地 `TOOL_THINKING_RESPONSE_FIELDS`/wrapper 识别副本，runtime 与 protocol-ir 只保留一份实现。
- 验证：protocol-ir 全量测试、runtime Anthropic 相关 lib 23 项、`anthropic_relay_runtime_integration` 20 项全部通过；protocol-ir/runtime 编译零警告；`appsdk reuse`、LOC 预算（protocol-ir 38199、总生产 LOC 197935，相对基线净减 731）与 architecture CI 门禁验证通过。剩余待迁大块为 Direct 路径。

### 8.16 已落地进度：Anthropic/Gemini 客户端 SSE 出站投影迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::client_sse_outbound`，统一拥有非 OpenAI Chat 客户端 SSE 输出转换：Anthropic 客户端事件信封 `{"event","data"}` 语义解包、`message_stop` 终态位置/语义类型校验、事件帧字节构造与 `terminal_frame_index` 投影；Gemini provider SSE 帧归一化、keepalive 跳过、失败事件投影、finishReason/promptFeedback 终态排序校验、client payload 投影回调接入与单 `data:` JSON 帧字节构造。
- 协议能力复用：Anthropic 投影消费 `anthropic_response_outbound` 的客户端事件序列；Gemini 投影复用 `provider_sse_json_codec` 中立归一化/分类、`gemini_terminal_semantics::prompt_block_reason` 终态判定与 `routecodex-v3-sse` 单一字段编码器；Responses 客户端 SSE 投影已由 `responses_response_outbound` 拥有，runtime `seal_v3_responses_client_sse_frames` 经核查仅剩 `ResponseStage::Frame` 故障注入与 `V3CommittedClientSseBuilder` attempt budget 封口薄层，未留纯协议转换。
- runtime 物理删除旧实现：`anthropic_relay_runtime_helpers.rs` 删除 `frame_v3_anthropic_client_sse` 内本地帧构造/终态校验、`build_v3_anthropic_client_sse_event_chunk` 与事件语义 helper，仅保留 `ResponseStage::Frame` wrapper、attempt budget 分配/封口与 observability 提取；`gemini_relay_runtime.rs` 删除本地 `project_v3_gemini_client_sse_frame` 与 `enqueue_sse_client_chunks` 逐帧分类/终态状态机，仅保留 relay SSE driver、graph 投影回调和 pending 队列调度。
- 对等测试：新增 `protocol-ir/tests/client_sse_outbound.rs` 9 项，覆盖 Anthropic 信封解包、帧字节、Responses->Anthropic events 全链路投影、缺失 events/非法终态/终止下标语义，以及 Gemini 单帧字节、多帧 keepalive 跳过、终态后拒绝、失败事件、promptFeedback 终态、malformed 与非法 finishReason；Anthropic/Gemini 既有集成测试全部通过。
- 验证与预算：`cargo check --workspace --all-targets`、protocol-ir 测试、runtime lib 346 项、Anthropic relay runtime/wire/mixed-pool 与 Gemini relay/characterization 5 个集成套件（20/10/4/25/3）、`appsdk verify .` reuse clean、LOC 预算、module boundaries、P0 guard、contract drift 与 `verify:v3-architecture-ci` 21/21 全绿；protocol-ir LOC 预算更新为 38376，runtime 生产 LOC 58996（较基线 75661 减少 16665），全库生产 LOC 198020（较 198666 基线净减 646）；未修改 Anthropic JSON 禁用文件、Direct/Provider SSE 文件，未安装或重启运行态。

### 8.17 已落地进度：Relay Provider SSE → canonical Responses 物化迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::relay_provider_sse`：由 protocol-ir 整体拥有四协议 provider SSE 到 canonical Responses 响应的物化、状态机推进、终态响应构造、错误/终止语义与 hooks/rewrite 编排：
  - Responses：`ResponsesProviderSseMaterializer`、typed event 应用、未知 output item 过滤与 drop 记录、keepalive/function_call arguments 归一化、`response.failed`/`response.incomplete`/`response.completed` 终态与 usage 默认值物化、`V3ResponsesSseSemanticHook` 编排。
  - Anthropic：`AnthropicProviderSseMaterializer`、`V3AnthropicSseReducerState` 事件推进、错误提取与应用区分、`validate_anthropic_provider_response_payload`、`message_stop` 终态校验、message → canonical Responses 投影与 typed object/event 观测。
  - OpenAI Chat：`OpenAiChatProviderSseMaterializer` 完整状态机（`done_seen`/`terminal_seen`/usage closeout/after-DONE/ping tail/空 sentinel/network_error）、Chat payload 校验与 hook 编排、`materialize_completion` 终态。
  - Gemini：`GeminiProviderSseMaterializer` candidate 累积、finishReason 终止优先级、provider event 记录与 `interpret_gemini_terminal` 终态解释。
  - 统一 `RelayProviderSseError` 与 `RelayProviderSseObservation` 观测契约，保留透明代理边界与错误分类。
- runtime 物理删除旧 provider SSE 物化实现与状态机：`provider_stream_materialization.rs` 收敛为 transport `SseStreamTransducer` 消费、observation/empty/deliverable 判定与薄调度 wrapper（336 行）；`responses_provider_event_codec.rs` 收敛为 runtime 错误/观测/hook 适配层（保留既有 20 项单元测试与 architecture map 锚点符号）。顺带清理迁移后失效的 `provider_sse_json_codec` / `responses_relay_runtime` 未使用导入。
- 对等测试：新增 `protocol-ir/tests/relay_provider_sse.rs` 12 项，覆盖四协议 materializer 终态、usage、hook rewrite、未知 item drop、错误/终止语义与缺终态/重复事件拒绝；runtime 既有 `responses_provider_event_codec` 20 项及 OpenAI Chat/Anthropic/Gemini relay、hub closeout/response semantics、Responses field parity 集成回归全部通过。
- 验证：`appsdk verify .` reuse clean（0 findings）；LOC 预算更新 protocol-ir 为 39529、全库生产 LOC 198392（相对基线净减 274 行）；P0 payload guard、contract drift、`verify:v3-architecture-ci` 21/21 全绿；未修改 Direct 路径与 Anthropic/Gemini 客户端 SSE 输出文件，未安装或重启运行态。

### 8.18 已落地进度：Direct 协议路径迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::direct_sse`：统一拥有 Direct/Relay 共享 typed SSE hook catalog（合并 runtime 重复的 `V3DirectSseTypedHookCatalog` 与 `V3RelaySseHookCatalog`，并收口 provider model identity instructions scrub 表与判定）、Direct 客户端 typed protocol projection、Responses streaming item-id/id-output-index 对账（`ResponsesSseItemIdReconciler`）、Anthropic tool-block SSE 事件表、Chat 客户端 SSE 折叠（`collapse_chat_client_sse_to_json` 与 reduce/materialize 阶段错误）以及 cc-sol/deepseek console-go chunk 兼容改写。
- 新增 `routecodex-v3-protocol-ir::direct_request_key_hooks`：Direct 四协议请求 key 视图提取与 hook 编辑整体从 runtime operation_runner 迁入，runtime `kernel.rs`/`lib.rs` 保留重导出薄入口，旧实现文件物理删除；request key hook 内联单测随模块迁入继续覆盖四协议。
- `provider_sse_json_codec` 新增共享首帧判定 `ProviderSseFirstFrameDecision`/`classify_provider_sse_first_frame_fields`：Direct/Relay 首帧 guard 仅保留 timeout、增量解码、replay 与 transport 错误投影，旧 runtime 首帧分类实现与 `DirectSseInitialFrameAction` 物理删除；`gemini_request_inbound` 新增 `gemini_model_from_endpoint_path`/`gemini_direct_endpoint_binding`，runtime Gemini Direct codec 与 Relay 共享该 endpoint 语义并删除本地重复表。
- runtime `direct_sse_consumers.rs`、`direct_client_sse_collapse.rs`、`direct_provider_projection/sse_observation.rs`、`relay_sse_hooks.rs`、`resp_chat_process_03_governed.rs` 与 `gemini_relay_runtime.rs` 收敛为薄调度、兼容重导出或错误映射；新增 protocol-ir 对等集成测试 `tests/direct_protocol_projection.rs` 7 项与 `direct_sse` 单测 8 项。
- 验证：protocol-ir 全量测试、runtime lib 331 项测试通过；`cargo fmt`、`cargo check -p routecodex-v3-runtime --tests` 通过；LOC 预算更新 protocol-ir 为 40745、总生产 LOC 198448（相对基线净减 218），`verify:v3-architecture-ci` 21/21 通过；未安装或重启运行态。

### 8.19 已落地进度：Provider 私有请求 compat 06 纯协议投影迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::provider_req_compat_06_{output_cap,reasoning_effort,deepseek,glm,image_placeholder,content_layout}`：纯协议/表驱动实现整体由 protocol-ir 拥有，包括 output cap 协议规格表、32768 本地 ceiling、facts/action 决策表与字段注入/裁剪；reasoning effort family 投影表、协议清理表与 minimax/drop/apply 清理、错误 reason 与 `OutboundProjectionDrop`；DeepSeek 目标判定与 tool choice 兼容；GLM 受影响 wire scope 的字段删除规则；default-text 图片占位投影与 `project_image_part`；以及被历史图片投影和图片占位共享的协议 content layout 表。
- runtime 只保留 compat stage 调度、错误/观测映射和薄 facade：`provider_req_compat_06_provider_compat.rs` 按 stage 顺序调用 protocol-ir 并把 `OutboundProjectionDrop` 映射为请求作用域投影记录；`protocol_contract.rs` 的 `project_image_part` 与 `protocol_content_layout.rs` 改为 protocol-ir 薄委托，`hub_v1` 旧 wrapper 删除；旧 runtime 五个纯协议实现文件物理删除。`provider_req_compat_06_drop.rs` 属于 runtime stage carrier（`ProviderReqCompat06Projected` + `V3ProjectionDropContext` 请求作用域落盘收口，依赖 runtime typed drop context，不是纯协议表），明确保留为 runtime 边界并在 function map 记录，不下沉。
- 对等测试：protocol-ir 新增 27 项单测，覆盖 output cap 全部 facts 组合、四协议字段名/alias/ceiling/非整数与 Gemini 非对象容器，reasoning effort 标准/DeepSeek/OpenCode Zen/MiniMax 投影与 drop 记录、协议清理和非法 effort 错误，DeepSeek/GLM 规则边界，图片占位在 Responses/OpenAI Chat/Anthropic/Gemini 下的消息、tool output 与函数响应投影，以及 content layout 全协议覆盖。
- 验证：protocol-ir 全量测试、runtime lib 319 项测试、`cargo check --workspace --all-targets`、`appsdk verify .` reuse clean、LOC 预算（protocol-ir 41661）、P0 guard、contract drift、chip netlist（35 circuit-pure files）与 `verify:v3-architecture-ci` 21/21 全绿；未安装或重启运行态，由 Main 在所有并行迁移合并后统一部署。
### 8.20 已落地进度：Direct thinking 兼容中间处理迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::direct_thinking_compat` 模块目录：`mod.rs` 整体承接原 runtime `shared_direct_thinking_compat` 的纯文本/JSON 投影（thinking tag 文本投影、受保护区间扫描、marker 前缀确认裁剪、output item 规划、output_text/reasoning item 转换与 JSON 归一化、完整工具类型判断）；`attempt.rs` 承接 `rewrite_v3_direct_thinking_attempt`、SSE 帧尝试改写、进度 snapshot 前缀裁剪、carrier 可改写判定、RawObject 原始字段保留与 `rewrite_v3_direct_thinking_tag_sse_frames`，复用 protocol-ir 既有 `build_v3_responses_client_sse_json_frame`、`sse_trees::responses_sse_tree` 分类与 `provider_sse_json_codec` arguments 归一化；`consumer.rs` 承接 `ThinkingTagConsumer` 状态机（原 transition 表整体迁移）与缓冲/终态/EOF/abort 语义，runtime 仅保留 async attempt-stream driver 与 `runtime_source` 错误映射。
- runtime 物理删除旧实现：`shared_direct_thinking_compat.rs` 收敛为两行符号重导出（保留 `chat_process_resp` 既有调用路径，不触碰禁止修改文件）；`direct_thinking_compat.rs` 删除全部文本/JSON/SSE 实现，仅保留 `DirectThinkingTagConsumer` 流水线驱动、错误映射及 `rewrite_v3_direct_thinking_attempt` 重导出；原全真 `&[(&str,bool)]` 白名单表改为普通 `const &[&str]` 切片（避免 table/reuse 误分类），无第二份实现。
- 对等测试：新增 `protocol-ir/tests/direct_thinking_compat.rs` 9 项，覆盖纯 reasoning 改写、混合可见文本/追加 reasoning item、progress snapshot 裁剪与归一化、opaque carrier/非 data 行/多 part 缺 content_index preserve、SSE frame rewrite 终态要求、consumer 缓冲/终态透传/EOF/缺失终态/未终止帧/超限错误、受保护区间与 marker 顺序、output plan 与 JSON 归一化全边界；原 6 项 shared 内联单测随模块迁入；runtime `direct_thinking_compat.rs` 新增 2 项 async driver 测试（终态改写 + 后续 chunk 透传、EOF 缺失终态 + source error 保留 + 空流）。
- 验证：`cargo test -p routecodex-v3-protocol-ir` 与 `cargo test -p routecodex-v3-runtime --lib` 全绿；`cargo fmt --all -- --check` 通过；LOC 预算更新 protocol-ir 为 42947、runtime 75661、全库生产 LOC 198448（相对基线净减 218，已与 PR #1061 重基并保留 §8.19）；`appsdk verify .` reuse clean、P0 guard、contract drift、`verify:v3-architecture-ci` 21/21 全绿；未修改 provider business content、provider compat 06、chat_process_resp 与 `resp_chat_process_03_governed.rs`，未安装或重启运行态。
### 8.21 已落地进度：Provider 业务内容判定与空响应策略迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::provider_business_content`：整体拥有 Responses / OpenAI Chat / Anthropic / Gemini 四协议（含 OpenAI Images JSON 边界）的 deliverable business content 判定、provider event business facts 累积、空 provider payload 摘要与 `EmptyProviderAttempt` failure reason 构造，以及协议判定表：
  - `PROVIDER_DELIVERABLE_TERMINAL_REASON_TABLE`、`PROVIDER_BUSINESS_CONTENT_HANDLERS`、`GEMINI_KNOWN_BUSINESS_PART_FIELDS`、`RESPONSES_COMPACT_ITEM_FAILURE_STATUSES` 与 `ProviderAttemptBusinessContent::observe_event` 全部集中在 protocol-ir；协议 handler 表直接采用 attempt/event adapter 与 empty-summary 函数指针行，避免运行时协议分派分支。
  - 保留既有语义：Anthropic projected `max_output_tokens` source-aware admission、Responses reasoning-only 不可授权完成但可在 output-cap truncation 携带、`content_filter`/`refusal`/`max_tokens` 终态表、Gemini filter/promptFeedback/opaque part 判定、Responses compact summary 可用性以及 Chat/Responses/Anthropic 空响应摘要格式；Unicode visible-text 判定复用 workspace 已锁定的 `regex` 依赖并加入 protocol-ir 显式依赖。
- runtime `provider_attempt_business_content.rs` 物理删除全部旧判定实现、adapter 表、摘要实现与内联旧测试（1333 → 191 行），仅保留 transport SSE observation 调度、runtime protocol 枚举映射、typed error 封装与薄 wrapper；`V3ProviderAttemptBusinessContent` 保留原类型与方法签名委托 protocol-ir。
- 对等测试：新增 `protocol-ir/tests/provider_business_content.rs` 11 项，覆盖原 runtime 6 项并补齐 source-aware admission、四协议终态/事件表、空响应摘要、Responses reasoning/truncation facts、compact summary 与 visible-text 边界；runtime lib 324 项与 OpenAI Chat relay 47、Anthropic relay 20、Gemini relay 25、hub closeout 32、response semantics 13、Responses field parity 14 集成回归全部通过。
- 验证：`appsdk verify .` reuse clean（0 findings）；LOC 预算更新 protocol-ir 为 43861、runtime 生产 LOC 54022（较基线 75661 减少 21639）、全库生产 LOC 198531（相对 198666 基线净减 135）；P0 payload guard、contract drift、`verify:v3-architecture-ci` 21/21 全绿；未修改 `provider_req_compat_06_*`、`chat_process_resp/**`、`resp_chat_process_03_governed.rs`、Direct thinking 与 Direct codec/SSE 文件，未安装或重启运行态。
### 8.22 已落地进度：Chat Process Response 中间处理整体迁入 protocol-ir（2026-12-29）

- 新增 `routecodex-v3-protocol-ir::chat_process_resp`，由 protocol-ir 整体拥有 Relay Chat Process response 的协议感知中间处理：`governed.rs`（response 治理注册/裁决表、branch plan、finish reason 判定、thinking/tool markup 治理与错误分类）、`tool_markup.rs`（tool markup 解析/收割、think block 与文本/工具编辑）、`refill.rs`（客户端工具存在判定、`RefillDecision` 决策表、四协议 continuation 请求构造、推理位置关联、Gemini parts 投影、业务输出收集、累积合并与 usage 写回）、`complete_chat_sse.rs`（完整 Chat SSE 解码、跨 chunk carrier 聚合、markup span 拼接、终态校验与改写帧编码）、`tool_thinking_hooks.rs`（thinking schema 注入、custom tool 包装、边界/续写判定与 turn-context）及 `codex_integer_values.rs`（Codex 工具整型值修正）；`lib.rs` 仅新增 `pub mod chat_process_resp;`。
- runtime 收敛为调度/观测/错误映射与薄 facade：`resp_chat_process_03_governed.rs` 保留 `V3HubRespChatProcess03Governed` / `V3HubRespChatProcess03Outcome`、hook profile/registry、typed error 映射、normalize/govern 编排和 call-map 锚点；`operators/chat_process_resp/` 的 `resp_chat_process_03_refill.rs`、`resp_chat_process_tool_markup.rs`、`resp_chat_process_complete_chat_sse.rs`、`tool_thinking_hooks.rs`、`resp_chat_process_codex_integer_values.rs` 仅保留兼容签名、runtime 上下文/配置/usage 映射与闭包注入；物理删除 runtime 旧实现和死 wrapper `strip_v3_tool_thinking_request_artifacts_at_resp03`、`classify_v3_hub_relay_tool_kind`、`resp03_has_markup`，并清理各自职责内的重复 helper 与 `hub_v1.rs` / `req_inbound_02_normalized.rs` 失效导入、死枚举与死函数。
- 共享复用：`complete_chat_sse::encode_rewritten_event` 成为唯一 SSE 帧编码实现，runtime `server_resp_outbound_06_client_frame.rs` 删除本地重复 encoder；Responses control marker 字段处理、text slot 遍历、refill 请求关联与历史访问、runtime 错误/协议映射和 tool markup 字段判定均做表化与去重，`appsdk verify .` 新增 reuse finding 消融至 0（reuse baseline 523 条未改）。
- 对等测试：protocol-ir `chat_process_resp` 46 项（governed、tool markup、refill 决策/四协议续写/累积/usage、完整 SSE 收口/跨帧 label、thinking hooks、Codex integer 修正）全通过，protocol-ir lib 174 项全通过；runtime lib 328 项、`hub_relay_response_semantics` 13 项、`hub_relay_runtime_closeout` 32 项、`req03_04_routing_foundation` 7 项、`responses_relay_field_parity_integration` 14 项全通过。
- 验证与预算：`cargo check -p routecodex-v3-runtime -p routecodex-v3-protocol-ir` 零 warning；`appsdk verify .` reuse clean（0 findings）；P0 payload guard、contract drift、`verify:v3-architecture-ci` 21/21 全绿；LOC 预算更新 protocol-ir 为 47834，全库生产 LOC 198666（已包含同期合入的 compat 06、Direct thinking 与 provider business-content 迁移）；未修改禁止文件、未安装或重启运行态，待并行线合并后由主流程统一 rebuild/install/restart。
### 8.23 已落地进度：Anthropic runtime facade 残留清理与 OpenAI Chat 校验下沉（2026-12-30）

- 物理删除 runtime 纯 facade 文件 `hub_v1/codecs/anthropic/anthropic_relay_runtime_codec.rs`（47 行）：6 个 Anthropic 客户端投影符号重导出迁移到 owned 的 `anthropic_relay_runtime.rs` 并继续经 `hub_v1.rs` glob 暴露给 `resp_inbound_02_normalized.rs`、`anthropic_relay_runtime_helpers.rs` 和集成测试；`V3HubProviderWireProtocol` -> `ProtocolId` 与 `V3HubTransportIntent` -> `transport_is_sse` 映射内联到 `project_json_response` / `project_buffered_sse_response` 两个最小调用点，直接调用 protocol-ir `project_v3_anthropic_client_response_with_refill_prefix_for_protocol`；无生产调用方的旧 `project_v3_anthropic_client_response_for_provider` facade 随之删除，`hub_v1.rs` 移除对应 `#[path]` 模块声明。映射保持 `OpenAiChat -> ProtocolId::OpenaiChat`、`Anthropic -> ProtocolId::Anthropic`、其余 -> `ProtocolId::Responses`，客户端真实 transport intent 语义不变。
- `anthropic_relay_runtime.rs` / `anthropic_relay_hooks.rs` 的转发层审计：`execute_v3_anthropic_relay_runtime*` 各公开入口分别被 server、CLI 与集成测试调用，保留为 runtime API 入口；`V3RelayProtocolCodec` 的 `provider_http_failure`/`request_failure_builder` 是 trait 必需方法；`anthropic_relay_hooks.rs` 的 `run_v3_anthropic_relay_runtime_req_inbound` 承担 Anthropic entry protocol fail-fast guard 与统一 req_inbound_02 调度，`V3HubReqInbound02Normalized` 访问器服务 `relay_request.rs` 与测试且其定义文件属于禁止修改范围，均保留并确认无额外纯转发 wrapper。
- 新增 `routecodex-v3-protocol-ir::openai_chat_validation`，承接原 runtime `openai_chat_codec.rs` 的全部 OpenAI Chat 请求/响应形状校验、JSON error/choices 校验、SSE `chat.completion.chunk` 校验与 `V3OpenAiChatCodecError` 分类；入口以布尔值接收 runtime 协议身份与 transport intent 判定，不在 protocol-ir 依赖 runtime 枚举。物理删除 runtime `hub_v1/codecs/openai_chat/openai_chat_codec.rs`（105 行）与 `hub_v1.rs` 模块声明；`openai_chat_relay_runtime.rs` 三个调用点直接引用 protocol-ir 校验/出站函数，集成测试 import 同步更新。
- 对等测试：新增 `protocol-ir/tests/openai_chat_validation.rs` 4 项，覆盖请求 messages 形状、错误 entry protocol、JSON choices/error 形状、非法 choice/error、SSE object/choices 形状与错误 provider protocol；runtime `hub_openai_chat_codec_characterization` 与 `responses_relay_field_parity_integration` 更新为直接验证 protocol-ir 校验，Anthropic relay runtime/wire 与 hooks/order contract 回归全部通过。
- 映射与验证：更新 `v3-mainline-call-map.yml` 的 OpenAI Chat 校验/投影、Anthropic client-intent projection 与 Responses->Anthropic field parity 边到 protocol-ir owner，`v3-function-map.yml` / `v3-verification-map.yml` 路径同步更新，重新生成 mainline caller-flow wiki；`appsdk verify .` reuse clean、LOC 预算（protocol-ir 47937、全库生产 LOC 198637）、P0 guard、contract drift 与 `verify:v3-architecture-ci` 全绿；未修改禁止文件，未安装或重启运行态，待 Main 统一部署。
### 8.24 已落地进度：Direct 协议相邻残留薄壳清理（2026-12-30）

- 新增 `routecodex-v3-protocol-ir::direct_response_compat`：拥有 Direct response compatibility profile-to-block 决策表与编译（`DirectResponseCompatProtocol` / `DirectResponseCompatWireProtocol` / `V3DirectResponseCompatBlock` / 泛型 Facts+Plan / `compile_direct_response_compat_plan`）、完整 response hook 组合（`normalize_v3_direct_complete_json_response` 组合 tool-markup + thinking 归一化，`rewrite_v3_direct_complete_response_attempt` 组合 tool-markup rewrite + thinking SSE rewrite）以及纯 JSON response compat 顺序（`apply_v3_direct_json_response_compat`：先 cc-sol 再 DeepSeek console-go）；`lib.rs` 仅新增模块声明。
- runtime 收敛为最小适配：`direct_response_compat_plan.rs` 仅保留 wire protocol enum 到 protocol-ir 协议 trait 的 5 行映射表与 Facts/Plan 类型别名（不再保留 plan 结构、规则表或编译逻辑）；`direct_response_hooks.rs` 直接重导出 protocol-ir 完整 hook，保留依赖 runtime response cipher owner 的 projection hook、namespace identity 恢复与 `ResponseStage::Project` fault 注入包装及 runtime compat context；`direct_thinking_compat.rs` 保留最小 async attempt-stream 驱动（`V3SharedProviderAttemptSseStream` 驱动 protocol-ir `DirectThinkingTagConsumer`）与 `runtime_source` typed error 映射；`protocol_helpers.rs` 的 JSON compat 顺序改为委托 protocol-ir，保留 attempt carrier、provider response compat stage owner、JSON attempt admission、SSE first-frame transport guard/timeout、流生命周期和 typed error 映射。
- 物理删除 runtime `shared_direct_thinking_compat.rs` 纯重导出 facade 及 `lib.rs` 模块声明；`resp_chat_process_tool_markup.rs` 改为直接引用 `routecodex_v3_protocol_ir::direct_thinking_compat::project_v3_thinking_tag_text_with_tools`，protocol-ir 完整 hook 直接由 runtime `direct_response_hooks.rs` 重导出，无第二份实现。
- 对等测试：新增 `protocol-ir/tests/direct_response_compat.rs` 11 项（profile 选择与 passthrough、chat profile 透传/规范化、未知 responses profile、profile/protocol 不匹配拒绝、reasoning capability 要求、complete JSON/SSE hook 组合、JSON compat 顺序），保留并迁移模块内决策表全变体/冲突检测测试；runtime direct_response_hooks 既有 projection hook 测试继续覆盖 runtime 边界。
- 验证与预算：protocol-ir 全量测试与 runtime lib 测试通过；`appsdk verify .` reuse clean（0 findings）；P0 payload guard、contract drift、`verify:v3-architecture-ci` 21/21 全绿；LOC 预算更新 protocol-ir 为 48197，全库生产 LOC 198627（相对 198637 基线净减 10，已重基并保留 §8.23）；未修改禁止文件、未安装或重启运行态，待所有并行迁移合并后统一 rebuild/install/restart。
### 8.25 已落地进度：Chat Process Response / Provider Compat runtime wrapper 收缩（2026-12-30）

- 基线 `main` `70905c06d4`（原始实现基线 `eabcde7209`）。本次仅清理 runtime 薄 wrapper/facade 与可下沉纯协议逻辑，不改变运行态安装与重启。
- protocol-ir 新增共享能力：
  - `projection_drop_log` 新增泛型投影载体 `ProjectedWithDrops<T>`（`node` + `drops`，实现 `Deref`）与 `record_projected_drops<T>`，统一完成请求作用域 restamp/emit 并返回节点；`V3ProjectionDropContext` 仍为 runtime typed control resource。
  - 新增 `provider_request_dry_run` 模块：拥有 dry-run 按 URL path（`/v1/messages`、`/chat/completions`、`/v1/responses`、`/responses`）构造协议兼容终端 payload、识别 `routecodex.v3.provider_response_snapshot`/`provider-response` 快照、解析并校验 `bodyKind`/`status`/`rawSse`/`body` 为 `CapturedProviderResponse`。
  - `chat_process_resp::complete_chat_sse` 新增 `projected_sse_frame_input(protocol, frames)`，拥有 SSE 帧解码、final event 跟踪与 `ProviderAttemptBusinessContent::observe_event` 事实累积。
- runtime 物理收敛与删除：
  - 删除 `operators/chat_process_resp/resp_chat_process_codex_integer_values.rs` 死 wrapper，`responses_relay_json_hooks.rs` 直调 protocol-ir；`resp_chat_process_03_refill.rs`、`tool_thinking_hooks.rs` 的纯协议判定改为 protocol-ir 直接别名并保留 runtime usage/request association/错误映射；`resp_chat_process_tool_markup.rs` 直调 protocol-ir `project_v3_thinking_tag_text_with_tools`。
  - `resp_chat_process_03_governed.rs` 删除四个 forwarding wrapper（thinking custom call restore、tool-thinking field strip、Anthropic/通用 thinking stream event map），改为 protocol-ir 直接 `pub(crate) use ... as ...` 别名；保留 stage orchestration、hook profile/registry、typed error 与协议枚举表。
  - `resp_chat_process_complete_chat_sse.rs` 删除 `projected_sse_frame_input` 副本与 `hub_v1.rs` 重导出，`relay_runtime_core.rs` 直调 protocol-ir；清理 `shared_direct_thinking_compat.rs` 失效导入。
  - `provider_attempt_business_content.rs` 收缩为 runtime 协议枚举 `From`、transport SSE observation 调度、typed `EmptyProviderAttempt` 错误封装与 Direct 兼容类型包装，删除死 `for_source`/attempt 判定 wrapper；非 Direct 调用点（`resp_chat_process_03_governed.rs`、Responses/Anthropic closeout、stream materialization、relay core）直接调用 protocol-ir。
  - 边界保留：`provider_req_compat_06_drop.rs` 仅剩 stage carrier 类型别名、profile/custom-tool binding 与 `record_projected_drops` 重导出，因依赖 runtime 请求作用域 `V3ProjectionDropContext` 而不下沉；`provider_request_dry_run.rs` 仅保留 `V3ProviderRequestDryRunNoNetworkTransport`（`ResponsesTransport`、无网络请求捕获）、`V3ProviderResp14Raw` 构造与 `V3ProviderError::ResponseBody` 错误映射，纯 payload/snapshot 协议逻辑已迁入 protocol-ir。
- 对等测试与验证：protocol-ir lib 211 项、runtime lib 305 项通过，runtime Anthropic/OpenAI Chat/hub request/response/closeout/field-parity 六组集成测试全绿；`appsdk verify .` reuse clean（0 findings）；设计/映射同步更新 `v3-function-map.yml`、`v3-verification-map.yml`、`v3.protocol_request_field_projection.modules.yml` 与 `v3-production-loc-budget.json`；LOC 更新 protocol-ir 48340、runtime 49576、全库 198564（相对基线 198637 净减 73）；P0 payload guard、contract drift、架构 CI 与 fmt 校验通过。
### 8.26 已落地进度：Relay 协议边界薄壳/桥接残留清理（2026-12-30）

- 基线 `main` `fff1a0b185`（已包含并行合入的 Anthropic facade、OpenAI Chat validation、Chat Process 和 Direct 残留清理）。protocol-ir 新增四个纯协议模块：`protocol_json_normalize`（OpenAI Chat request / Responses response 经嵌入 registry 的往返归一化，共享 `registry::roundtrip_embedded_protocol_json` 与 `IrJsonSurface`，不再保留两份骨架）、`request_inbound_normalize`（Responses history merge/等价判断、caller-agent projection key 表驱动 scrub 与检测、accepted contribution/effective tool declarations、Anthropic inbound canonicalization）、`response_inbound_normalize`（source terminal 事实与 Anthropic JSON projection context/投影）、`request_outbound_dispatch`（四协议 outbound handler 表、projection transforms、unmapped/previous_response_id drop 汇总与 custom tool 分支）。
- runtime 物理删除薄壳与桥接：`hub_v1/protocol_ir_bridge.rs` 整体删除并移除 `hub_v1.rs` 模块声明；`hub_v1/codecs/anthropic/anthropic_codec.rs` 纯 facade 删除，`hub_v1.rs` 直接重导出 protocol-ir，characterization 测试直接调用 protocol-ir 符号；`outbound_format_policy_chip.rs` 删除迁移后失去消费者的 `OUTBOUND_TARGET_NAMES`/`outbound_names`/`outbound_target_name` 与旧测试，保留 transport stream intent circuit；`request_outbound_format.rs`（465 → 191 行）、`req_inbound_02_normalized.rs`（501 → 109 行）、`resp_inbound_02_normalized.rs`（357 → 341 行）收敛为边界适配。
- runtime 明确保留的最小边界与原因：`hub_v1` typed request/response struct、entry/transport/provider 枚举与枚举映射、`ProviderRespCompat02ProviderCompat` raw 读写、`Arc<Value>` payload take/set、`V3HubResponsesAcceptedChatContribution` 兼容结构；outbound 的 `V3OutboundTargetProtocol` 别名、Responses/Anthropic entry 校验表、Gemini preprojection `include!` 与 runtime drop adapter、transport intent chip 及 `provider_req_compat_06` drop 映射；response 侧 Gemini 业务响应投影仍走 runtime `gemini_responses_codec`。这些边界依赖 runtime enum/typed struct/typed error/drop context，不下沉到 protocol-ir。
- 地图与预算更新（已重基并保留 §8.23–§8.25）：`v3-function-map.yml` 将 Anthropic codec owner 改为 protocol-ir 并登记四个新模块及 runtime 薄壳 owner_boundary；`v3-mainline-call-map.yml` 重映射 outbound dispatch 与 Anthropic protocol-ir 边；`v3-verification-map.yml` 与 `v3-resource-operation-map.yml` 清理旧文件路径并登记新模块；`v3.protocol_request_field_projection.modules.yml` 更新 owner/paths；LOC 预算更新 protocol-ir 为 49163，全库生产 LOC 198548（相对 198637 基线净减 89），runtime 生产 LOC 48737（较 75661 基线减少 26924，本任务较迁移前净减 839）。
- 验证：`cargo check` 零 warning；protocol-ir 全量测试通过（含新模块对等测试）；runtime lib 测试与 Responses/Anthropic/OpenAI Chat/Gemini relay 及 field parity 集成回归通过；`appsdk verify .` reuse clean（0 findings）；P0 payload guard、contract drift 与 `verify:v3-architecture-ci` 21/21 全绿；未安装或重启运行态。

### 8.27 已落地进度：Protocol IR SSE/Stream 状态机与中间处理净删消融（2026-12-30）

- 基线 `main` `15fe2be5e3`，独立 worktree 完成；合入最新 `origin/main`（`107d38643e`，含 engine/direct/runtime 并行消融与 refill 修复）后重基预算，仅保留 `routecodex-v3-protocol-ir` 内消融变更，未触碰 `engine.rs`、runtime、运行态安装/重启。
- 状态机与 SSE 树物理消融：
  - `sse_trees/sse_terminal_fsm.rs` 439 → 130 生产 LOC：删除无生产消费者的 12 行转移表、plan/guard/公开包装与死 API，保留 `ObserveTerminal -> Terminal`、`ReceiveStart -> Streaming`、`ReceiveDelta AwaitingStart -> Streaming`、`ReceivePing` 保持语义；`sse_table_engine.rs` 收敛到终态 FSM 唯一实现并删除旧副本。
  - `sse_trees/openai_chat_sse_tree.rs` 1357 → 1146、`responses_sse_tree.rs` 1465 → 1272：JSON document 改为 Value-backed，删除 `V3OpenAiChatJsonChoice/Message/Content/ContentPart/ToolCall`、16 变体 `TypedOutputItem`、`ItemPayload`、`MessageContentPart`、`ReasoningSummary`、`V3ResponsesSseUsage`、`V3ResponsesSseResponseError` 等层级，保留外部 reducer/projection API、拒绝边界、字段规范化顺序与扩展保留；合并 usage/part 解析重复 helper。
  - `relay_sse.rs` 1212 → 1178：删除只写不读 `ClientItemState.tool_meta_emitted`，抽 `emit_content_delta`/`emit_reasoning_delta`/`emit_deferred_usage` 替换多条投影路径重复块；`anthropic_stream.rs` 969 → 910：复用共享 `V3SseExtension`/字段 helper/扩展收集与序列化，删除只写不读 metadata 字段；保留 Anthropic 本地严格 FSM 及三张 delta 表。
  - `relay_provider_sse.rs`、`provider_sse_json_codec.rs`、`stream_accumulator.rs`：删除无消费者 `Default`/accessor/包装和只写状态字段，保留四协议 materializer 独立终态语义。
- 中间处理与协议投影收敛：
  - `chat_process_resp/governed.rs` 1981 → 1923：三枚协议路由 enum + 三个 match 调度器折叠为 `ProtocolHandler` 函数指针表；合并 apply_patch 归一化与 thinking 字段剥离 helper。
  - `gemini_request_outbound.rs` 1551 → 1476、`gemini_request_inbound.rs` 1066 → 1053：共享 native/generic 消息 call-name 收集与 binding path 解码，合并 image/file/obj/arr/lookup helper。
  - `tool_markup/harvest.rs`+`sse_rewrite.rs`、`provider_business_content.rs`：共享 harvested 工具调用分解与字段索引 helper，合并 Gemini 非空对象 part 判定。
  - `anthropic_codec.rs`/`responses_to_anthropic.rs`/`anthropic_response_outbound.rs`/`anthropic_request_field_projection.rs`：drop 构造与 SSE block frame helper 收敛，删除 6 个零生产者错误变体。
  - `responses_request_inbound.rs` 1921 → 1867：本地重复 `table_fsm` 改为共享 `routecodex-v3-config::table_fsm`，table 查询闭包下沉共享 helper；`registry.rs` 1141 → 994、`hooks.rs` 68 → 38、`diagnostics.rs` 134 → 129：删除重复 Hook 校验与死 `MissingProtocolTable`，校验错误构造闭包化；各 request/response outbound 文件清理恒等包装/死形参/重复 helper。
- 等价验证：`cargo fmt --all --check`、`cargo check -p routecodex-v3-protocol-ir -p routecodex-v3-runtime`（0 error/0 warning）、protocol-ir lib 235/235、protocol-ir 集成 383/383、runtime lib 300/300 与 runtime tests 563/563（1 ignored）全绿；未修改任何集成测试断言。
- 预算与缺口：与最新 `origin/main`（`107d38643e`）合并后，`routecodex-v3-protocol-ir` 生产 LOC 更新为 44945（main 46390 基础上再减 1445）；全库生产 LOC 191640（相对当前 193087 基线净减 1447，`nonempty` 181941）。本任务相对原 `15fe2be5e3` 基线实测消融贡献为 -1533 行；相对合入后的当前基线 -1447 行，未达到 ≥2000 行硬目标，当前基线缺口 553 行。经多轮逐文件审计，剩余大块为 token/白名单/state-machine parity 逻辑与受 chip/table 门禁保护的表及字段；继续删除需要跨协议共享 codec 或开放受保护文件/运行态属主，未越界强行削减。
- 未安装或重启运行态；PR/CI 状态以交付回执为准。
