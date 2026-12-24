# AppSDK 文档与 Skill 治理审计（2026-12-23）

## 审计范围

- 根目录 `AGENTS.md`
- 文档入口与 `docs/agent-routing/`
- 项目 Skills：`.agents/skills/rcc-dev-skills/`、`.agents/skills/rcc-v3-architecture/`
- AppSDK 项目声明：`.appsdk/project.json`
- AppSDK 要求的项目级实证验证 Skill：`.agents/skills/verify-routecodex/`

本审计记录文档和 Skill 治理现状；历史 `docs/goals/`、`docs/audits/`、`docs/loops/` 不改写，只标记为非当前合同。

## 审计结论

| 维度 | 现状 | 结论 | 重建动作 |
| --- | --- | --- | --- |
| 根 `AGENTS.md` | 269 行，混合合同、错误链、运行时所有权、缺陷流程、PR 流程与工作树流程 | 过长，且重复 `rcc-dev-skills` 的操作性流程 | 保留最高优先级合同与路由，详细条款拆入 `docs/agent-routing/15-transparent-proxy-contract.md` 和 `60-delivery-lifecycle.md` |
| 文档导航 | 缺失 `docs/README.md`，入口散落在 `AGENTS.md`、`docs/architecture/README.md` 和 Skill | 缺少单一文档导航和文档状态分层 | 新增 `docs/README.md`，定义合同、架构、设计、验证、历史五层 |
| `rcc-dev-skills` | 包含 Inbound/Outbound 长篇政策、Provider 400 长流程与 Review 细则 | 与 `AGENTS.md` 双重真源 | 压缩为触发、路由、流程、停止条件和证据报告；Provider 400 细则下沉 reference |
| `rcc-v3-architecture` | 仅指向 `AGENTS.md` 和 `rcc-dev-skills` | 浅层 pass-through，但被多个治理 map/脚本登记，不能静默删除 | 重建为实际架构查询 Skill，保留现有路径绑定 |
| AppSDK 验证 Skill | `.appsdk/project.json` 未声明 `verification_skill`；无 `features/` | AppSDK 治理闭环缺失 | 新增 `.agents/skills/verify-routecodex/`，包含 Launch / Doctor / Drive / Evidence / Cleanup / Helpers 和 3 个 Feature |
| P0 Agent 守卫 | 当前主工作树 `verify-agent-p0-payload-control-guard.mjs` 失败：首屏缺少 P0 批量替换、控制面隔离和模块边界条款 | 治理红线未落在 Agent 入口首屏 | 将 P0 守卫块放入 `AGENTS.md`、`rcc-dev-skills`、`rcc-v3-architecture` 前 40 行并复验 |
| 工作树规则冲突 | 根 `AGENTS.md` 的 `/Volumes/extension/worktrees/routecodex/` 要求与本地全局规则存在覆盖关系 | 需要保留当前项目硬约束并显式记录为项目覆盖 | 保留在 `AGENTS.md` 顶部摘要，完整流程拆入 `70-worktree-and-layerfs.md` |

## 验收标准

- `appsdk verify .` 通过，且 `verification_skill` 指向 `.agents/skills/verify-routecodex`，`verification_feature_count` 为 3。
- `node scripts/architecture/verify-agent-p0-payload-control-guard.mjs` 通过。
- `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh` 为可执行文件，完成 Launch → Doctor → Drive → Cleanup 自证，清理后证据仍存在。
- `docs/README.md` 和 `docs/agent-routing/00-entry-routing.md` 的当前入口链接全部存在。
- 纯文档与 Skill 修改不触发生产构建、安装或重启。