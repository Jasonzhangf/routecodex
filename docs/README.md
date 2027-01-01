# RouteCodex 文档入口

本页是项目文档的单一导航入口。根目录 [AGENTS.md](../AGENTS.md) 与 [v4/AGENTS.md](../v4/AGENTS.md) 维护最高优先级项目合同；本页只负责分发不同类型的文档入口，不复制合同或执行细则。

## 当前有效入口

| 需要回答的问题 | 权威入口 |
| --- | --- |
| 使用说明、安装渠道、CLI 与 API 示例 | [README.md](../README.md) |
| 项目合同、优先级、硬护栏 | [AGENTS.md](../AGENTS.md) |
| V4 合同、零手写红线与必过门禁 | [v4/AGENTS.md](../v4/AGENTS.md) |
| V4 架构与 Ontology 蓝图 | [v4-architecture-and-ontology-blueprint.md](../v4/docs/architecture/v4-architecture-and-ontology-blueprint.md) |
| V4 WebUI 与视觉规范 | [v4/DESIGN.md](../v4/DESIGN.md) |
| V4 隔离环境实证验证 | [verify-routecodex-v4/SKILL.md](../v4/.agents/skills/verify-routecodex-v4/SKILL.md) |
| AppSDK 项目治理 | [AppSDK 治理路由](agent-routing/50-appsdk-governance.md) |
| 任务入口与路由 | [任务入口](agent-routing/00-entry-routing.md) |
| DoR / DoD、完成标准与证据门槛 | [完成合同](agent-routing/05-foundation-contract.md) |
| 透明代理、运行时与控制面合同 | [透明代理合同](agent-routing/15-transparent-proxy-contract.md) |
| 错误分类、错误终态与幂等边界 | [错误与幂等合同](agent-routing/16-error-and-idempotency-contract.md) |
| 构建、测试、安装、重启与发布渠道 | [交付路由](agent-routing/20-build-test-release-routing.md) |
| 普通工具与 servertool 生命周期 | [工具路由](agent-routing/30-servertool-lifecycle-routing.md) |
| 任务证据与记忆 | [记忆路由](agent-routing/40-task-memory-routing.md) |
| 缺陷、Review、PR、合并与资源收口 | [交付生命周期](agent-routing/60-delivery-lifecycle.md) |
| 工作树根目录与 LayerFS 同步 | [工作树与 LayerFS](agent-routing/70-worktree-and-layerfs.md) |
| 共享表引擎说明 | [crates/appsdk-table-engine/README.md](../crates/appsdk-table-engine/README.md) |
| AppSDK 通用治理规则 | `~/.agents/skills/appsdk-project-governance/SKILL.md` |

## 文档分层

- 合同（Contract）：`AGENTS.md`、`v4/AGENTS.md` 与 `docs/agent-routing/`。定义当前边界、优先级和完成标准，冲突时以合同为准。
- 架构与设计（Architecture / Design）：`v4/docs/architecture/` 与 `v4/DESIGN.md`（历史设计文档保留在 `docs/design/`、`docs/architecture/`）。
- 验证（Verification）：`v4/.agents/skills/verify-routecodex-v4/` 记录可复现的公开入口实证配方和证据要求。
- 任务记录（History / Evidence）：`docs/goals/`、`docs/audits/`、`docs/loops/`、`docs/patrol/`、`note.md`、`MEMORY.md`。它们是过程与历史证据，不自动成为当前合同。

## 读取规则

1. 先读 `AGENTS.md` 与 `v4/AGENTS.md`，再到本页选择入口；不要从历史 goal、audit 或旧 wiki 反向推断当前合同。
2. 代码任务先定位唯一 owner、allowed/forbidden paths、相邻调用边和 required gates，再读实现。
3. 纯文档、Skill 或规则修改只检查受影响内容和引用，不运行构建、安装、重启或全量生产 gate。
4. 新增当前有效文档必须从本页或 `docs/agent-routing/00-entry-routing.md` 可达；新增历史记录放在对应历史目录并在文中标明状态。
5. AppSDK 治理校验以 `appsdk verify .` 与 `appsdk verify v4` 为准；V4 实证验证由 `v4/.agents/skills/verify-routecodex-v4/` 承担。
