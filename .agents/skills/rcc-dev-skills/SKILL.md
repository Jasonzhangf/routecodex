---
name: rcc-dev-skills
description: "RouteCodex V3 开发与排障：按 AppSDK 治理与 feature maps 定位首次偏离和唯一 owner，保持透明代理语义，完成公开入口验收。"
---

# RouteCodex V3 开发与排障

## P0: 禁止脚本批量替换与 Architecture Guard

- P0 禁止脚本批量替换：严禁用 Python / Node / Perl / sed / awk 等临时脚本、shell loop、正则替换命令、编辑器宏或 transformation script 做跨文件或同一文件多位置的语义批量替换。必须逐文件读取并核实上下文，用 apply_patch hunk 修改；formatter 或 canonical generator 只处理声明的机械生成产物，不得做语义改写。
- P0 控制面 / Architecture Guard：控制面与业务数据面物理隔离；typed control resource / MetadataCenter 控制资源绝不能进入 request/response payload；payload 不得重建控制状态。请求侧 cleanup（request-side cleanup）必须 fail-fast，禁止 silent strip；改动严格限制在对应 handler/SSE/outbound 或 transport/handler/outbound owner。
- P0 模块边界前置：先锁定模块定义、owner、allowed/forbidden paths、相邻调用边和 resource relations 资源关系，再核对方案越界与 diff 越界。功能验证 -> live 闭环 -> code review（code review 最后执行）。

## Scope

- 项目合同以 [AGENTS.md](../../../AGENTS.md) 为准，文档导航见 [docs/README.md](../../../docs/README.md)，AppSDK 治理见 [AppSDK 治理路由](../../../docs/agent-routing/50-appsdk-governance.md)。
- 本 Skill 只维护 V3 开发、排障、缺陷和交付的操作流程与按需路由；不复制项目合同、AppSDK 通用规则或长 SOP。
- 纯文档、规则或 Skill 修改只检查受影响内容、引用和治理结构；不为文档编辑运行构建、安装、重启或全量生产 gate。

## Protocol Field Rule

- Inbound 只做 parseable request/response 的 complete, lossless conversion；不筛选业务字段，缺失转换由 Chat Process 补齐，不以此拒绝或丢弃源字段。
- Outbound 机械应用声明的 target allowlist。完整有效但无映射的业务字段记录 warning 和 scoped local diagnostic evidence，仅从 provider wire 省略，mapped remainder 继续运行；allowlist absence alone 不导致本地中止、provider 重选或合成状态。
- malformed registered values、invalid pairings、control leaks、source-schema invalidity、capability failures 和真正不可表示的协议边界保留各自 owner 与结果，不归入 allowlist absence。

## Command-First Flow

开始修改前先完成 [Definition of Ready](../../../docs/agent-routing/05-foundation-contract.md)：确认 `requirement_id`（或局部文档修正的授权来源与范围）、变更类别、唯一 owner、受影响 maps、错误/幂等影响和验证路径；未受影响项可标 N/A，纯文档或 Skill 修改不进入运行态门禁。

1. 读 `AGENTS.md`、受影响 DAG 和当前任务笔记。DAGPipe 模块从[图入口](../../../docs/architecture/dagpipe/README.md)定位；复用未变图的有效校验。独立设计审查仅在用户或项目明确要求时启动。
2. 按 feature 查询四张 map，确定唯一 owner、允许/禁止路径、调用边和 required gates，再读对应源码。绑定缺失只阻止依赖它的修改，不扩大排查范围。

   ```bash
   rcc_task_feature='<feature_id>'
   rg -n "feature_id: ${rcc_task_feature}" \
     docs/architecture/v3-resource-operation-map.yml \
     docs/architecture/v3-function-map.yml \
     docs/architecture/v3-mainline-call-map.yml \
     docs/architecture/v3-verification-map.yml
   ```

3. Debug 用同一请求的原始证据定位首次偏离，再按已接受计划补正图/gate、取得红测、修改 owner、完成黑盒回归。每个 non-2xx 除已确认传输失败外，仍须查根因和请求形状；切换 Provider 成功不关闭原错。
4. Provider HTTP 400 按[Provider HTTP 400 专项流程](references/05-provider-http-400.md)处理；不能用后续 fallback、换 key、项目整体兼容性提高或其他 Provider 成功替代该缺陷的根因与修复验收。
5. 功能/修复使用真实 HTTP、WebSocket、CLI 或公开 consumer 验收，记录稳定测试 ID 与实际命令。受控上游可以使用，但源码字符串检查和未经过公开入口的 mock 不能替代行为证据。Provider 错误与业务响应的回归要求沿[透明代理合同](../../../docs/agent-routing/15-transparent-proxy-contract.md)。
6. 按映射运行受影响测试和 `npm run verify:v3-architecture-ci`。umbrella 已覆盖的子 gate 不再单跑；未覆盖的必需项仍执行，新输入只使受影响证据失效。修改 AppSDK 治理声明或验证 Skill 时，另运行 `appsdk verify .` 和受影响验证流程。
7. 运行时变更在本地 gate 通过后沿[运行验收](references/50-rcc-config-ssot.md)完成 build、install、配置检查、正式 restart、各 listener health 和同入口回放；PR CI 可并行，不以其等待阻止候选验收。原失败样本必须覆盖；真实客户端工具须证明完整身份、参数、执行结果及后续配对，200 或 `requires_action` 不算工具成功。
8. 面向用户的 Feature 或验证路径变化时，更新 [verify-routecodex-v4](../../../v4/.agents/skills/verify-routecodex-v4/SKILL.md) 对应 `features/` 文件，执行隔离 Launch → Doctor → Drive → Evidence → Cleanup，并确认证据跨清理存活；普通文档修改不触发该流程。
9. 交付前按 [DoD 的 D1-D6 维度](../../../docs/agent-routing/05-foundation-contract.md)核对所有适用项，并按[错误与幂等合同](../../../docs/agent-routing/16-error-and-idempotency-contract.md)补齐受影响的错误分类或幂等矩阵；不要用前一层证据推断后一层完成。

## Defect Lifecycle

缺陷 intake、issue 独占工作树、每次 managed restart 后样本审计、测试 ID 写回确认及资源收口，统一见[缺陷合同](references/60-defect-lifecycle.md)和[交付生命周期](../../../docs/agent-routing/60-delivery-lifecycle.md)。重复回归须进入映射的回归测试。已有 issue 和有效证据直接复用。

## Review Gate

Review 的触发、角色与提交/集成顺序沿项目 AGENTS.md 和全局宿主合同；本入口不新增审查节点。适用 Review 在作者完成必要验证后执行，finding 修复只补受影响验证。候选、安装运行与 main 交付分开记录，不增加 SHA、冻结快照或身份包装；未交付部分如实保留。

独立审查回执和必需 CI 检查全部通过后，修复与消融 PR 默认直接合并到 `main`，不等待人工 GitHub `approve`；若分支保护仅因 `REVIEW_REQUIRED` 阻塞，直接执行 `gh pr merge <pr> --merge --admin` 完成合并并清理 worktree。

## Routes

只读取本次问题对应的行。配置、样本位置与当前运行状态沿项目真源，不在入口复制。

| 当前问题 | 读取 |
|---|---|
| AppSDK 治理、验证 Skill 或文档结构 | [AppSDK 治理](../../../docs/agent-routing/50-appsdk-governance.md) |
| DoR / DoD、变更类型矩阵 | [完成合同](../../../docs/agent-routing/05-foundation-contract.md) |
| 错误分类、终态与幂等矩阵 | [错误与幂等合同](../../../docs/agent-routing/16-error-and-idempotency-contract.md) |
| Provider 请求内故障切换（无跨请求健康子系统） | [Provider 请求内故障切换](references/15-provider-health-single-state.md) |
| owner、路径或 gate 变化 | [绑定迁移](references/40-owner-registry.md) |
| 首次偏离与请求/响应 dry-run | [Pipe debug](references/10-pipedebug-flow.md) |
| 协议、SSE、continuation | [协议边界](references/25-protocol-sse-continuation-boundary.md) |
| 普通工具、原生搜索、有界 refill 或旧 servertool 残留 | [工具合同与退役边界](../../../docs/agent-routing/30-servertool-lifecycle-routing.md) |
| ToolThinking / Toolreason 投影 | [专项差异](references/26-toolreason-dryrun-diagnostic.md) |
| 配置、安装、重启、live replay | [运行验收](references/50-rcc-config-ssot.md) |
| typed Error 链 | [错误路径](references/96-unified-error-path-audit.md) |
| provider/model 指定或选错模型 | [模型绑定](references/96-v3-selected-provider-model-binding-sop.md) |
| continuation 前缀漂移 | [前缀对照](references/97-continuation-cache-compliance.md) |
| Provider 请求失败、切换或耗尽 | [请求与错误诊断](references/98-provider-request-dryrun-and-request-error-debug.md) |
| Provider HTTP 400 定位与修复 | [Provider HTTP 400](references/05-provider-http-400.md) |

## Report

按[反馈合同](../../../docs/agent-routing/05-foundation-contract.md)和[交付生命周期](../../../docs/agent-routing/60-delivery-lifecycle.md)分别报告 source、test、build、install、restart、health、replay、review、merge 与未完成项。详细命令、原错和阶段结果留在原证据记录中，不为汇报重验或复制整份清单。登记或派发缺陷不代表修复完成。