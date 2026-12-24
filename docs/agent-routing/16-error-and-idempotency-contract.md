# 错误与幂等合同

本页是跨切面的治理合同，不复制 [透明代理合同](15-transparent-proxy-contract.md) 的完整协议条款，也不替代 `.appsdk/requirements.json` 的需求账本。它规定：任何变更在进入 DoD 之前，必须怎样描述错误边界和幂等边界。

## 错误分类治理

错误不是日志文案，也不是由某个调用点临时拼出的 HTTP 状态。每条失败路径必须绑定：

1. **source**：失败发生在哪一层，保留原始失败原因。
2. **owner**：唯一负责分类、恢复和终态决策的模块。
3. **boundary**：错误留在内部，还是允许到达客户端；是否进入业务 payload。
4. **recovery/health**：是否切换候选、是否改变 Provider/账号健康、是否进入恢复 trial。
5. **terminal evidence**：客户端最终看到什么，内部留下什么 typed Error/诊断证据。

| 错误类别 | 唯一 owner 入口 | 处理与恢复 | 客户端边界 |
|---|---|---|---|
| 本地请求解析、注册值、不可表示协议边界 | Inbound / Codec / Compat 对应 owner | 保留真实原因；只在合同声明的不可表示或非法边界拒绝，不能因本地偏好缩小可转发流量 | 只有真实不可交付边界进入客户端错误；不得伪造 Provider 错误或健康失败 |
| Provider HTTP 错误 | Error chain + Runtime / Provider 责任边界 | 保留真实 status、headers、body、cause；当前请求排除失败的 Provider ID 及其全部候选；按声明路由选择其他合规候选 | 非最终候选的 Provider HTTP 错误留在内部；最后一个合格完整 HTTP witness 按 transparent proxy 合同投影；最后或唯一候选失败不制造健康惩罚或恢复探测 |
| Provider 业务响应 | Runtime / Provider transport | 一旦响应作为 model/business content 返回，RouteCodex 不做语义审判；非法工具参数、非法工具调用和配对的客户端错误结果忠实转发 | 不因模型生成的业务内容错误切换 Provider 或生成 502；不压制、不改写、不静默删除 |
| 本地响应处理、空或不可交付结果 | Runtime / Error / Response governance | 进入同一 typed Error chain；按合同完成 deliverable 判定后走重试/重选；内部 502 只在完整交付判定后成立 | 不得把未完成业务伪装成正常响应；耗尽时按合同给出最后合格 witness 或可检测的传输终止 |
| 取消与本地未发送失败 | Runtime / Target | 释放本次尝试所有权；不修改 Provider 健康、不推进恢复 cadence、不生成虚假的成功或失败 receipt | 不产生伪造的业务成功，不把取消变成 Provider 健康失败 |
| 观测、WebUI、诊断副作用 | Server / Runtime 观测 owner | 非阻塞隔离；失败必须留下显式 warning；不得反向阻塞启动或业务响应 | 不改变业务状态、不改变恢复状态；诊断只产生 observation，不恢复、不重置、不顺延业务 cooldown |

### 错误合同不变量

- Provider HTTP 错误与 Provider 业务响应严格分离；模型生成的非法工具调用不是 Provider HTTP 错误，也不是 Provider 健康失败。
- 内部错误、冷却、重试与路由诊断只保存在 typed control resource 或 Error chain；不得通过 request/response payload 传递，也不得从 payload 重建控制状态。
- 一个请求内失败的 Provider ID 不能被再次选择；成功只由完整的业务治理结果和 `v3.execution.attempt_success_receipt` 证明，HTTP 2xx 头、首个业务帧、空结果、未完成 SSE 和显式诊断都不是成功 receipt。
- 自动恢复不得合成独立 Provider 请求；其他请求不等待 recovery trial，继续沿声明后继路由。
- 新增或修改错误路径必须更新唯一 owner、错误分类和红绿测试；存在真实失败样本时，必须通过相同公开入口和相同语义重放验证，不能用换 Provider 成功关闭原错。

## 幂等治理

RouteCodex 的幂等分成三个域。三者使用不同身份和不同副作用边界，不能用一个“接口幂等”概念混在一起。

| 幂等域 | 身份/幂等键 | 必须保证 | 禁止 |
|---|---|---|---|
| 请求尝试与恢复 | `(request_id, attempt_ordinal, selected_candidate)`；恢复使用对应 cooldown episode 与 generation | 同一请求不重试同一失败 Provider ID；一次尝试只提交一次结果；旧 receipt、旧 acquisition 或旧 generation 不得修改新 episode；取消只释放所有权 | 同一失败身份循环重发；用后续尝试覆盖旧请求的已提交状态；把本地 502 当作账号健康证明 |
| 控制面状态变更 | 完整 Provider 身份 `(listener, provider_id, interface_id, model_id, auth_alias)` 及 episode/版本；active-key 使用 `v3.target.active_key_attempt` 身份 | 同一次 health、cooldown、trial、affinity 或 active-key 变更原子提交；重复执行同一释放操作幂等；接受的业务成功才能清除对应恢复 episode | 陈旧 receipt 覆盖新 episode；诊断改变业务恢复时间；取消推进冷却；把队列状态并入 Provider 健康 |
| 交付流程 | `request_id`、`requirement_id`、issue/bug ID 与 PR 身份 | intake 去重；同一工作线一个 writer；同一 PR 只合并一次；清理只按记录中的精确 PID 和资源身份执行 | 重复开互斥工作线；按进程名或猜测删除资源；未核对状态就重复执行副作用 |

### 每次状态变更必须填写的幂等矩阵

涉及请求尝试、健康、冷却、恢复、路由亲和、队列或交付资源的变更，必须在设计/评审记录中明确以下列：

| 列 | 要求 |
|---|---|
| Operation | 被执行的单一动作 |
| Identity | 稳定幂等键、episode 或 generation |
| Preconditions | 只有满足什么状态才允许执行 |
| Repeat behavior | 重复执行的返回值与副作用；是否 no-op |
| Stale/cancel behavior | 旧 receipt、旧 acquisition、取消、迟到结果如何处理 |
| Observable proof | 通过哪个公开入口、控制面查询或测试能读回结果 |

### 幂等边界

- **代理控制面幂等不等于外部业务副作用幂等。** 没有目标协议或客户端提供的业务幂等键时，RouteCodex 不能宣称 Provider 业务操作 exactly-once；必须声明可能的重复副作用风险，并只保证本仓库拥有的请求尝试、健康状态、恢复 ownership 和交付回执不重复。
- 请求级排除、恢复 trial、Provider 健康、active-key 队列和观测计数各自由其架构 owner 定义身份；实现与测试必须引用这些身份，不得自行拼接近似键。
- 路由亲和身份使用 [路线亲和本体](../architecture/v3-route-cache-affinity-ontology.md) 的完整四元组；观测身份与 attempt 身份使用 [非阻塞观测与恢复本体](../architecture/v3-nonblocking-observability-and-recovery-ontology.md) 的定义；资源身份与允许写入者以 [资源操作地图](../architecture/v3-resource-operation-map.yml) 为准。

## DoD 检查点

- D3（Error Contract）：是否新增或修改失败路径？是否绑定 source、owner、boundary、recovery/health 与 terminal evidence？
- D4（Idempotency Contract）：是否改变请求尝试、控制面状态或交付资源？是否完成幂等矩阵并覆盖重复、陈旧、取消路径？
- 任何一项缺失时不能判定 `solved`；纯文档改动只在受影响合同出现错误/幂等规则变化时需要填写相应项。