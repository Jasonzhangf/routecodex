# RouteCodex V3 原子语义与唯一入口/出口审计

日期：2026-12-08 UTC
审计基线：[远端 main `fbd2584f98fa609d134e10f8d480fe0baa6ce141`](https://github.com/Jasonzhangf/routecodex/commit/fbd2584f98fa609d134e10f8d480fe0baa6ce141)（包含 #745）。本地工作目录落后两次提交且有未提交资料；本次从已核对的远端基线抽取干净源码，未切换、修改或覆盖工作树源码。对照前两份本地审计与本机 HumanAgent 项目已有的 7 条 bug。只审 V3 生产路径；V4、旧兼容 shim 和测试专用分支不计成生产旁路。

## 1. 裁决口径

**每层对自己的语义负责：一个输入契约、一个裁决点、一个提交或可区分的终态出口。** 多种公开协议和多种触发来源可以并存；进入同一语义后不得各自解读、写状态或重复提交。失败、取消、过期属于同一出口的不同结果，不是各开一条旁路。对跨进程或磁盘操作，不要求强行用一个锁；要求失败回读能区分“未生效”“已生效但后续失败”“结论待恢复”，且重试有明确归属，不会重复提交。

对照 `AGENTS.md` 的 Runtime Ownership、Architecture Truth、错误与 SSE 规则；`docs/architecture/dagpipe/README.md` 与目标图；`v3-resource-operation-map.yml`、`v3-function-map.yml`、`v3-mainline-call-map.yml`、`v3-verification-map.yml`。审计顺序：对象和 owner → 迁移条件/代次 → 操作与真实副作用 → 出口/读回 → 公开黑盒证据。静态图或命令绿不代表真实接线、安装或上线。

**结论：发现 3 项可独立提报的新问题，1 项待验证的用量处置缺口，另有 3 组旧问题应更新原票而非重报。** 新问题均给出源码证据和公开入口验证；未运行受管服务或生产流量，未把可能在线发生的现象写成已发生事故。

| 编号 | 建议优先级 | 最早偏离 | 处理 |
|---|---|---|---|
| RC-A01 | P1 | 普通 Provider 成功可以清掉新生成的冷却，跳过匹配恢复的所有权核对 | 新报；优先修 |
| RC-A02 | P1 | 路由配置写入先于修订落账；并发读改写缺共同基线 | 新报；与已有配置单先去重 |
| RC-A03 | P1 | Active Key 同一派发结果在三套编排里各自决定语义与收尾 | 新报；若既有编排票覆盖相同验收，挂原票 |
| RC-V01 | 待定 | 用量事实失败后，覆盖缺口也写失败时被原路径吞掉 | 先做双故障与重开读回；若证实再报 |
| RC-R01–03 | 原票优先级 | Error01、SSE 封口、Responses Relay 私有编排仍需闭环 | 更新现有票，不重新计数 |

以下源码路径均相对于上述提交，缩写 `runtime/` = `v3/crates/routecodex-v3-runtime/src/`；其他路径按 crate 名与 `src/` 定位。各项均可由项目负责人在当前 main 复核。

## 2. 新发现：对象状态、迁移、动作

### RC-A01 · Provider health：未持有恢复许可的普通成功能解除后来进入的冷却

- **对象/所有者**：Server 提供 listener 级保管范围；Provider health 持有完整 `provider/interface/model/key` 的路由资格及冷却代次。会话动作计数和 Target 活跃账号队列是独立资源。合同要求一小时冷却由该次冷却授予的真实业务尝试恢复；短 429 按自己的超时语义处理。
- **运行源码路径**：Direct `runtime/kernel/direct_runtime_helpers.rs:340`、Relay `runtime/hub_v1/skeleton/unified_attempt.rs:169` 进入 `runtime/provider_failure_runtime_policy_health.rs:72–115`。持许可但过期的回执已有保护；无许可的普通成功走同文件 `:785–814`。随后 Provider `health.rs:995–1042` 在同一写锁内调用 `record_key_success`，后者 `:1964–2010` **无条件移除该键的 `provider_cooldown_probes` 与 `auth_key_cooldowns`**。这与调用点 `:1037–1039`“普通业务成功不解除在途冷却”的注释相反。相比之下，`:1380–1435` 的专用恢复入口会检查 acquisition 和冷却截止时刻。`runtime_projection.rs:345–367` 还会把发现冷却时的普通成功计入恢复时长。已有测试 `business_recovery_stale_settlement_tests.rs:137–159` 的普通成功控件是新建、未冷却的 health；不能覆盖先派发、后进入冷却、再完成的并发顺序。
- **最小方案**：保留正在跑的普通请求可返回业务成功。把“当前冷却代次解除”收口在 Provider health 的合格结算内；无许可或旧许可不得清掉后来进入的冷却、抢占新试验或制造恢复时长。普通成功对其会话及普通无冷却身份的行为保持。明确何种统计在冷却代次内仍可更新，不用全局拒绝成功来过门禁。
- **公开验收**：独立 listener + 受控上游；先挂住身份 A 的一个正常请求，再用其他实际请求使同一完整身份 A 进入长时冷却（或者用现有公开管理入口设置可核对的同类冷却），随后让旧请求成功。旧请求照常返回；A 仍在冷却池，后续请求不提前重新选 A；许可试验完整成功后才清除一次。并加新代次替换、同 Provider 不同 interface/key/model、两个 listener 隔离控件。只看记录状态和上游实际捕获，不要求用用户真实账号复现。
- **证据等级**：源码可达和实际写入已确认；竞争顺序及暴露程度未通过公开入口实测。

### RC-A02 · Config Management：一次路由动作可“返回失败但真实配置已变”，且并发没有共同事务基线

- **对象/所有者**：Config Management 持有 authoring、备份、修订与发布结果；Admin 负责协议解析和映射，管理面的配置写入不等于运行中的 listener 已重载。合同见 `v3.config_management`。
- **提交断点**：`routecodex-v3-config-mgmt/src/store.rs:190–217` 先原子替换 `config.toml`，再追加 revision，后者失败直接通过 `?` 返回。 `:237–267` 的另一条 authoring 实现同样顺序，且注释声明“任一步失败不改变原配置”；它是否有当前生产调用，不作为本票成立前提。Admin `api/routes.rs:1188–1219` 把这个失败转成 HTTP 错误；`provider_onboarding.rs:834–847` 把它转成 `route_commit_failed`。单文件 rename 的原子性不等于此动作的原子性。
- **并发断点**：`PUT /api/routes` 在 Admin 读、修改整个 selection 后才进提交；绑定入口同样先读取再编译。`store.rs:198–202` 读取 SHA 用于写修订，不拿它与接收 mutation 的基线做 CAS。`:108–139` 对修订账本是 list → last.seq+1 → 覆写；同一主文件的并发更新和其他 revision writer 没有在此共享事务保护。是否在某个部署额外串行化需在验收验证；两路共享源码入口已确认。把“无配对修订”和“覆盖并发更新”分成两个断言，默认同一根因归一票。
- **最小方案**：让 Config Management 接收 end-to-end 变更及基线，串行应用于一个 authoring owner 或明确返回冲突；一套持久化提交/恢复路径给出未写入、已提交（含对应可读修订）、或已提交待补记的显式结果。无需为了凑形式新增透传层或承诺跨文件瞬间提交。保留已声明的运营 reload 分离语义。
- **公开验收**：隔离配置与修订目录；经 `PUT /api/routes` 或 `POST /api/providers/routes/bind` 设置修订端不可写/不可解析但主配置可写，比较操作结果、`GET /api/routes` 与 `GET /api/revisions`，并在重开后读回。同步放行两个以同一基线、修改不同池的请求：两改可共存或一个明确冲突，不能两成功丢一改；账本 seq 不重复、结果与各次实际落盘相符。故障测试只触碰临时目录。
- **证据等级**：写入顺序、错误映射和散布的读改写已确认；未对在用配置注入错误或并发流量。

### RC-A03 · Target Active Key：状态表已唯一，派发结果解释、错误输出和 episode 结束并未唯一

- **对象/所有者**：对象是一个实际派发的 episode，键含 listener/group/pool/完整身份及选择代次。Target 持有 queue、计数、绑定、hold/tail；Runtime 交付该次实际派发的 typed outcome；Error 的健康/重选独立。Project 规则规定第四次才变更、取消/发送前失败中性，副作用只施加一次。
- **确定的旁路**：Direct `runtime/kernel/direct_runtime_helpers.rs:1230–1254` 对 `original_source` 分类、真失败写 queue 后 close、关闭旧 retry，状态错误保留原 source 的 typed 错误；共有 Relay `runtime/hub_v1/skeleton/relay_runtime_shared.rs:440–469` 对 terminal source 或诊断 source 二选一、写两次接口，并以字符串返回状态错误；Responses Relay `runtime/hub_v1/codecs/responses/responses_relay_runtime.rs:548–579` 只用 policy diagnostic source，独立处理缓存的 failure event、sink、错误包装。SDK fault 还有 `runtime/provider_failure_runtime_policy.rs:935–960` 的单独结算。共同调用 Target 不消除在上游的语义分叉。Target `active_keys.rs:568–636` 对第四次会关 episode，平时更新计数后由调用方另行 close，二者目前是分步提交。
- **最小方案**：保留 Target 持有状态，由一个 typed outcome 结算入口在一次临界区内完成去重、实际派发核验、代次、计数、hold/tail、绑定失效和 episode disposition；Runtime 和协议 codec 只提供同一份真实 cause 与派发证据。原始 HTTP witness 与持久化告警留在各自轨道，不让 Target 接管传输。耐久化仍可按已有合同在锁外完成：项目明确允许“已在内存应用，耐久失败显式报告”，不能把这项已认可设计误报成竞态修复。
- **公开验收**：经已注册的三种模式真实 HTTP 入口，使用同一组五类事件：第四次真实派发失败、前三次后业务成功、预发送本地失败、取消、Error 算子故障但仍有原 Provider HTTP witness。比较实际上游发送次数、公开队列/健康读回、当前请求是否排除整个 Provider、其它独立请求是否还能按规则选账号、以及终态。另测旧代次完成和重复回调不增加次数。基线 `npm --prefix v3 run test:v3-active-key-selection` 之外，应为跨模式同一组输入补公开回归。
- **证据等级**：分类、收尾、错误形态三套路径确证；不能仅凭源码声称现网已有重复计数或错归因。

## 3. 待证与已有事项复核

### RC-V01 · 用量事实的“双失败”未保留覆盖处置（先验证，不直接定为生产 bug）

`docs/architecture/dagpipe/graphs/v3.provider_usage_persistence.graph.json` 清楚区分事实落盘、明细留存和处置发布。`routecodex-v3-server/src/webui_observability/persistence.rs:1059–1117` 在事实失败后保留受限明细，但对 `mark_fact_write_failure` 的结果用 `let _`；这与下一分支明确合并 detail/gap 错误不一致。Debug writer `observability_store.rs:616–633` 的该方法会写覆盖标记，确实可失败。Read `:1412–1439` 的 `coverage_unavailable` 回退只在覆盖账本为空且已有事实时触发，不能单靠它推断既有正常覆盖文件会标记新失败。先查 writer 告警/关机 flush 或重建是否在真实流程完整承接；用带旧覆盖记录的临时账本同时使 fact 与 coverage 落盘失败，比较当时与重开后的统计完整性、公有记录详情、缺口与告警。有可信告警或自动修复则说明设计边界；若对外仍显示完整且丢缺口，再登记为观测层问题。不要影响业务转发。

### RC-R01 · Error01 source：#744 仍是候选；Server 与 Runtime 的真实入链必须分别核销

- 已有 `BUG-proj--Users-fanzha-0004`、`…-0005`。Server `handlers/health_meta.rs:24`、`console/impl_bulk.rs:1144,2198` 仍直接构造 Error01；后者的不同语义分别复核，不把测试构造算成正式入口。Runtime `nodes.rs:645–754` 会在候选决策里构造 Error01，真正上报又经 `direct_plain_error`；`operation_runner/request_ingress.rs:39–45` 对 resolve operator fault 也直接组装。出错后为了携带原业务证据的最低层 *故障保底* 应明确标注，与普通生产入口分开，不强迫失败的 Err01 递归调用自己。
- [#744](https://github.com/Jasonzhangf/routecodex/pull/744) 复核时仍未合入（候选头 `ea833f0e`）；不能把此前另一个候选 SHA 的测试算给它，也不能把 Runtime 门禁扩展自动算成 Server 修完。候选过滤不应产生 Error01；真实终止失败恰好进入一次；故障保底保持原完整的 HTTP status、headers、body，不合格 witness 不伪造客户端成功。覆盖 HTTP/WS 管理面与业务 scope，按 owner 分证据。

### RC-R02 · 客户端 SSE：共用 builder 不是共用封口所有者

- 已有 `BUG-proj--Users-fanzha-0020`。#735 已移除 Gemini 每帧自封口，不重报。当前可见正式路径仍至少含：共用 Relay `runtime/hub_v1/skeleton/relay_runtime_core.rs:47–82`、Anthropic codec `anthropic_relay_runtime_helpers.rs:82–123`、Responses codec `responses_relay_runtime.rs:1073–1115`、Direct `kernel/direct_runtime_helpers_stream.rs:450–485`。Direct 多轮聚合 `kernel/direct_kernel_entrypoints.rs:398–439,603–619` 又从已处理帧构建一个同型 sealed object。多轮聚合可以是独立逻辑对象，但应明确一轮 Provider attempt 与最终 client delivery 的边界、预算交接和唯一可写出口；仅靠 `seal...` 计数不能证明用户收了两次。
- 验收：四协议各自的真实公开入口，尤其 native Gemini 多帧（不能以 Responses 入口对 Gemini 上游作替身）、直接/跨协议、截断、合法 refusal/content_filter、local aggregate bytes 超限和 refill。每帧都低于 cap，累计 wire bytes 分别略低、略高，检查只有一次成功终态，失败尝试没有业务帧，不产生 Provider cooldown；受管运行证据独立记。业务字符、事件语义、工具 call ID/参数与下一轮配对不能随收口改变。

### RC-R03 · Responses Relay 私有编排及结构欠债

- 已有 `BUG-proj--Users-fanzha-0008`（并核对 `…-0006 / …-0007 / …-0011`）。当前 `responses_relay_runtime.rs:240–459,485–600` 的独立控制流真实存在，且拥有 RC-A03 的独立效果；shared Relay 的重选、封口、终态应与它按行为对照，不按代码行数决定合并。模块 reverse import、未见调用的 export 另归结构处理；未核实 feature/下游的零引用不直接删。#736 已删 retention crate、拆 kernel/include 与政策模块，不能再原样提旧发现。
- `operation_runner/precompiled.rs:74–153` 的动态 per-execution binding 仍存在；锁取出 operator 后才运行，不认定为模型请求被全局串行化。作为所有权可追溯与性能待证，不因出现 Mutex 或 Value 自动报运行缺陷。SSE 调试和 Provider WebSocket 投影若是独立协议边界，不与正式客户端业务帧混算，先证明接线和语义重叠。

## 4. 交办与闭环

1. **先报 RC-A01、A02、A03，经项目 canonical bug intake 做根因级去重**；若已有覆盖相同条件与验收的票，追加本次锚点与公开验收，不重复建票。RC-V01 先验证，RC-R01–03 更新原票。
2. 每张回执列审计编号、正式 bug ID、去重或新增、候选 owner、首个可见偏离、真实入口的验收用例。没有 canonical receipt 就直说未登记，不用聊天/临时列表冒充。
3. 本次授权范围：审计、移交、登记。**不**据此派发修复、开 worktree、修改代码、部署或重启。各票后续按现行项目合同，分开保留源码、公开入口、安装、运行、独立审查及上线回执。
4. 当前未覆盖：全量协议矩阵、历史兼容导出外部消费者、生产可达性、具体冲突频率、日志覆盖写入的故障实测。源码锚点用当前 main 复核；如后续合并改变责任边界，以具同一验收的最新证据替代本文。
