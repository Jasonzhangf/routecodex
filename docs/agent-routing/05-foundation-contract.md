# 总纲、Definitions of Ready 与 Definitions of Done

## 目标

把所有可影响运行时的变更，统一收口为一个默认完成合同。路由、细节、实现顺序都可以后置，但“什么算做完”必须先定。

## Definition of Ready (DoR)

进入修改前必须确认；缺失项只阻塞依赖它的修改，不扩大无关排查范围。

1. 合同、治理规则或运行行为变更已进入 `.appsdk/requirements.json`，并给出唯一 `requirement_id`、`request_id` 和授权来源；局部文档修正必须记录授权来源、影响范围以及为何不改变合同。
2. 已选定本次变更类别，并据此确定验证档位（见下方变更类型矩阵）。
3. 已绑定唯一 owner、受影响 feature map、allowed/forbidden paths、相邻调用边和必需 gates。
4. 已判定错误合同与幂等合同是否受影响；受影响时按 [错误与幂等合同](16-error-and-idempotency-contract.md) 准备分类和幂等矩阵。
5. 已选定验证路径与证据级别；只有运行态变更才预先纳入 build、install、restart 和 live replay。
6. 已检查当前 active requirement 是否存在与旧合同、旧 Skill 或旧设计冲突的条款。

## 默认原则

1. 先定总纲，再进路由。先确认目标、边界、验证证据，再决定落点。
2. 先看 function map / mainline call map / verification map / mainline source / wiki，再改实现。必须先定位模块边界、允许路径、禁止路径、主线调用边、required gates 和 review surface。
3. 先找唯一 owner，再改实现。允许路径和禁止路径必须先锁定。
4. 先红后绿。必须先证明当前问题存在，再改唯一真源。
5. 运行时改动先完成必要构建，再按受影响行为做安装与真实入口验证。工具、文档和 gate 改动使用对应公开入口，不触发无关生产重启。
6. 先样本复测，再宣布完成。若存在真实失败样本，必须在线重放同一入口/同一语义样本。
7. 完整且重大的 milestone 完成作者验收、准备提交或集成时，做一次整体功能与架构 review。内部节点和纯文档不单独触发。要判断：
   - 结果是否正确
   - 架构是否正确
   - 是否存在 fallback / 临时绕路 / 补丁式修复 / 错层修复
   - 是否出现“结果对了但实现层错了”的情况
8. 先完整闭环，再扩展细节。完成合同优先，补充优化后置。
9. 数据与控制必须分流。能从原始请求/响应负载直接获得的数据字段，优先且只认原始 payload，不允许从中间上下文、零散传递语义、日志侧写或多次派生中重复获取；`MetadataCenter` 只承载控制语义，不替代原始 payload 的数据真源。

## Definitions of Done (DoD)

每个变更按适用性填写以下六个维度。未受影响的维度可以标为 N/A，但不能因为“之前某层通过”省略；“所有适用 gates 全绿”才可进入 `solved` 终态（见 [交付生命周期](60-delivery-lifecycle.md)）。

| DoD 维度 | 必须回答的问题 |
|---|---|
| D1 Scope & Requirement | 对应哪个 `requirement_id`？本次变更类别、授权来源和风险边界是什么？ |
| D2 Boundary & Owner | 唯一 owner、affected feature map、allowed/forbidden paths、DAG、相邻调用边与资源关系是什么？ |
| D3 Error Contract | 失败属于哪一类？source、owner、boundary、recovery/health、terminal evidence 是什么？是否保持 Provider HTTP 错误与业务响应分离？ |
| D4 Idempotency Contract | 请求尝试、控制面状态和交付资源各自的幂等身份、重复行为、陈旧 receipt/cancel 行为和副作用边界是什么？ |
| D5 Verification Evidence | 红测、绿测、公开入口黑盒、必要白盒、`appsdk verify .`、隔离实证及必需架构 gates 的实际证据是什么？ |
| D6 Delivery & Closeout | 是否需要 build/install/正式 restart/health/same-entry replay/sample audit？Review、CI、PR merge、远端回执、资源清理和 `solved/open` 结论是什么？ |

## 变更类型矩阵

| 变更类别 | 必需 DoD 档位与门禁 |
|---|---|
| 文档、Skill、治理规则 | D1、D2、D5（受影响链接/引用、`appsdk verify .`、P0 guard、合同漂移检查）；不触发构建、安装、重启 |
| 非运行时代码 | D1、D2、D3/D4（如相关）、D5（受影响测试、编译、scoped consumer） |
| 运行时行为 | D1-D6；受影响测试、公开入口黑盒、必要时 build/install/restart、health、同入口 replay、样本审计 |
| 协议字段 / 错误 / Provider 健康 / 恢复 | 运行时档位 + 原始样本对照、同一 Provider 身份验证、错误终态与幂等矩阵证据 |
| 面向用户的 Feature | 运行时档位 + 更新 `v4/.agents/skills/verify-routecodex-v4/features/` 并完成隔离 Launch → Doctor → Drive → Evidence → Cleanup |
| Chip / 规则表 / 接线 | D1、D2、D5（`chip-change-gate` 双路红绿、registry/reuse/zero-branch、`chip-netlist build --strict`） |

## 默认闭环顺序

```text
问题/需求
  -> 根因与唯一 owner
  -> red test / failing sample
  -> 修改唯一真源
  -> affected tests / necessary compile
  -> applicable install and authorized managed restart
  -> affected public-entry replay or scoped consumer verification
  -> one overall milestone review at integration boundary
  -> commit / CI / merge main / push / cleanup
  -> 记录结果与未完成项
```

## 证据门槛

- 只做局部测试，不可宣称闭环完成。
- 只做 build/install，不可宣称线上可用。
- 只做 `/health`，不可宣称问题已修复。
- 只做泛化 smoke，不可替代失败样本复测。
- 没有真实证据，必须明确写剩余风险。
- 验证结束但架构 review 不过，也不能宣称完成。

## 路由职责边界

- 总纲文档只定义完成合同，不定义具体模块实现。
- 路由文档只决定去哪里看、去哪里改，不决定什么叫完成。
- Skill 只定义可复用动作序列，不替代总纲证据门槛。
