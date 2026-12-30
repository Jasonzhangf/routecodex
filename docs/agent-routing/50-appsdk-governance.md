# AppSDK 项目治理路由

本页是 RouteCodex 使用 AppSDK 治理的入口（当前基线 `AppSDK 0.1.0044` / `appsdk@17ebfba480e1b6abc7825bf8ad7b03a6f05b9c8b`）。通用治理方法沿已安装的 `~/.agents/skills/appsdk-project-governance/SKILL.md`，表声明与重复包装壳整改沿 `~/.agents/skills/appsdk-project-governance/references/table-spec.md`（`Table Taxonomy v1` 10 类正名表 + `table_tool.py check-standard`）；本页只记录项目绑定和必须验证的门禁，不复制完整 AppSDK 规则。

## 项目绑定

唯一项目治理声明是 [.appsdk/project.json](../../.appsdk/project.json)。当前绑定：

- `skeleton`: `v3/crates/routecodex-v3-runtime`
- `operators`: `v3/crates`
- `config`: `v3/crates/routecodex-v3-config`
- `blackbox_test_command`: `npm run verify:empirical`
- `verification_skill`: `.agents/skills/verify-routecodex`

不要在 `v3/` 或 `v4/` 下创建第二份根项目配置来覆盖本文件；这些目录若存在自己的局部 `AGENTS.md` 或 `.appsdk`，只在进入该子域时按其局部合同执行。

## 验证分层

`appsdk verify .` 只证明最小声明、目录、需求和验证 Skill 结构存在，不证明代理真实入口行为。完成判断分为：

1. **治理结构**：`appsdk verify .` 与 P0 Agent guard 通过。
2. **静态架构**：受影响 map、DAG、节点 owner 与调用边一致；`verify:v3-module-boundaries` 校验声明归属，`verify:v3-runtime-module-dag` 校验 runtime 内部顶层模块依赖不越过基线，`verify:v3-chip-netlist` 校验芯片注册与零手写分支纯度；不维护锁死 Rust 内部函数名或源码字符串的伪门禁。
3. **公开入口**：`npm run verify:empirical`（驱动隔离多协议配置、JSON/SSE 4 协议转发、Provider 错误解耦切换、空响应 502 恢复、工具标记收割与托管 `server restart`）及当前 feature 对应的公开入口黑盒测试通过。
4. **隔离实证**：`.agents/skills/verify-routecodex/` 的 Launch → Doctor → Drive → Evidence → Cleanup 闭环通过，证据在清理后仍存活。
5. **运行交付**：只有 runtime 变更才需要构建、安装、正式 `rccv3 restart`、health 与同入口 replay。

前一层通过不能推断后一层通过。

## 文档与 Skill 变更流程

1. 读 `AGENTS.md`、本页、受影响 `docs/agent-routing/` 入口与对应 Skill。
2. 修改唯一真源；不要在 AGENTS、Skill 和 reference 中复制同一合同。Skill 只保留触发条件、稳定命令、路由和停止条件。
3. 若涉及 `v3/` 或 `v4/` 的运行行为，先定位 feature map 与 required gates；纯文档或 Skill 修改不触发构建和重启。
4. 修改面向用户的 Feature 或验证路径时，同步更新 `.agents/skills/verify-routecodex/features/` 并重新采集隔离证据。
5. 运行受影响治理检查：

   ```bash
   appsdk verify .
   node scripts/architecture/verify-agent-p0-payload-control-guard.mjs
   node scripts/architecture/verify-agent-contract-drift.mjs
   node scripts/architecture/verify-repository-filesystem-governance.mjs
   npm run verify:v3-runtime-module-dag
   ```

   `verify:v3-runtime-module-dag` 冻结在 [runtime 模块依赖基线](../../architecture/v3-runtime-module-dependency-baseline.json)。新增或增大的顶层模块依赖会失败；删除引用会报告 `reduced`。crate 根再导出路径会解析到实际定义模块，不能借 `crate::Symbol` 隐藏跨模块边。确需新增依赖时显式更新基线并在审查中说明理由，不能通过批量替换代码绕过。

6. 若改了受管 Chip、表或接线，再执行 `chip-netlist build --root . --strict --require-registry --enforce-reuse --enforce-zero-branch` 和对应的 `chip-change-gate` 流程；此流程不由普通文档编辑触发。

7. 修改合同漂移检查或规则本身时，运行 `node scripts/tests/agent-contract-drift-red-fixtures.mjs`，确认 Provider 关联 key 数阈值等 active requirement 回归样例仍被拒绝；修改 runtime 模块依赖门禁时运行 `node v3/scripts/tests/v3-runtime-module-dag-red-fixtures.mjs`。

## 要求与证据

- `.appsdk/requirements.json` 是跨任务需求和决策的权威账本。修改合同边界前先查对应 requirement，不要把新决定只写进 Skill 或聊天记录。合同引用的 active requirement 版本和关键阈值变化后，必须同步唯一合同并运行 `verify-agent-contract-drift.mjs`；该检查内置 Provider 关联 key 数阈值回归样例。
- 项目级实证验证必须使用隔离端口、隔离 `HOME` 和临时状态目录，只能通过公开 CLI/HTTP 入口驱动；不得读写生产 `~/.rcc/config.toml` 或 4444/7777。
- 成功和失败都必须按本次运行记录的精确 PID 清理进程、端口和 scratch 目录；证据目录独立于 scratch，清理后必须仍然存在。
- 发现治理漂移时先记录 `doc drift`、`harness gap` 或 `product gap`，再修复唯一 owner；不得用另一个入口的成功替代失败路径的证据。