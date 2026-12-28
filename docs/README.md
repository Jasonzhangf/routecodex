# RouteCodex 文档入口

本页是项目文档的单一导航入口。根目录 [AGENTS.md](../AGENTS.md) 维护最高优先级项目合同；本页只负责把不同类型的文档分发给对应入口，不复制合同或执行细则。

## 当前有效入口

| 需要回答的问题 | 权威入口 |
| --- | --- |
| 项目合同、优先级、硬护栏 | [AGENTS.md](../AGENTS.md) |
| AppSDK 项目治理 | [AppSDK 治理路由](agent-routing/50-appsdk-governance.md) |
| 任务入口与路由 | [任务入口](agent-routing/00-entry-routing.md) |
| DoR / DoD、完成标准与证据门槛 | [完成合同](agent-routing/05-foundation-contract.md) |
| 透明代理、运行时与控制面合同 | [透明代理合同](agent-routing/15-transparent-proxy-contract.md) |
| 错误分类、错误终态与幂等边界 | [错误与幂等合同](agent-routing/16-error-and-idempotency-contract.md) |
| Provider 健康单状态/单表设计 | [V3 Provider Health Single-State Single-Table Design](design/v3-provider-health-single-state-design.md) |
| 架构职责与调用边 | [运行时真源路由](agent-routing/10-runtime-ssot-routing.md) |
| 架构 map、Wiki 与 DAGPipe | [架构入口](architecture/README.md) |
| V3 统一协议转换引擎与类型化 Protocol IR | [设计文档](design/v3-protocol-ir-unified-conversion-engine.md) |
| 构建、安装、运行验收 | [交付路由](agent-routing/20-build-test-release-routing.md) |
| 普通工具与 servertool 生命周期 | [工具路由](agent-routing/30-servertool-lifecycle-routing.md) |
| 任务证据与记忆 | [记忆路由](agent-routing/40-task-memory-routing.md) |
| 缺陷、Review、PR、合并与资源收口 | [交付生命周期](agent-routing/60-delivery-lifecycle.md) |
| 工作树根目录与 LayerFS 同步 | [工作树与 LayerFS](agent-routing/70-worktree-and-layerfs.md) |
| V3 开发与排障流程 | [rcc-dev-skills](../.agents/skills/rcc-dev-skills/SKILL.md) |
| V3 架构查询流程 | [rcc-v3-architecture](../.agents/skills/rcc-v3-architecture/SKILL.md) |
| 隔离环境实证验证与 Feature 地图 | [verify-routecodex](../.agents/skills/verify-routecodex/SKILL.md) |
| AppSDK 通用治理规则 | `~/.agents/skills/appsdk-project-governance/SKILL.md` |

## 文档分层

- **合同（Contract）**：`AGENTS.md` 与 `docs/agent-routing/`。定义当前边界、优先级和完成标准，冲突时以合同为准。
- **架构事实（Architecture）**：`docs/architecture/`。机器可读 map、DAGPipe 图和生成审阅面共同描述 owner、调用边、资源流和必需验证。
- **设计（Design）**：`docs/design/`。解释实现取舍；若设计与当前合同或 map 冲突，先修合同或 map，再更新设计。
- **验证（Verification）**：`docs/verification/` 与 `.agents/skills/verify-routecodex/features/`。记录可复现的公开入口实证配方和证据要求。
- **任务记录（History / Evidence）**：`docs/goals/`、`docs/audits/`、`docs/loops/`、`docs/patrol/`、`note.md`、`MEMORY.md`。它们是过程与历史证据，不自动成为当前合同；被当前入口显式引用时才作为本次任务的依据。

## 读取规则

1. 先读 `AGENTS.md`，再到本页选择入口；不要从历史 goal、audit 或旧 wiki 反向推断当前合同。
2. 代码任务先定位唯一 owner、allowed/forbidden paths、相邻调用边和 required gates，再读实现。
3. 纯文档、Skill 或规则修改只检查受影响内容和引用，不运行构建、安装、重启或全量生产 gate。
4. 新增当前有效文档必须从本页或 `docs/agent-routing/00-entry-routing.md` 可达；新增历史记录放在对应历史目录并在文中标明状态。
5. AppSDK 治理校验以 `appsdk verify .` 为准；项目级实证验证由 `.agents/skills/verify-routecodex/` 承担。