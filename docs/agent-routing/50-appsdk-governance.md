# AppSDK 项目治理路由

本页是 RouteCodex 使用 AppSDK 治理的入口。通用治理方法沿已安装的 `~/.agents/skills/appsdk-project-governance/SKILL.md`；本页只记录项目绑定和必须验证的门禁，不复制完整 AppSDK 规则。

## 项目绑定

唯一项目治理声明是 [.appsdk/project.json](../../.appsdk/project.json)。当前绑定：

- `skeleton`: `v4/skeleton`
- `operators`: `v4/operators`
- `config`: `v4/config`
- `blackbox_test_command`: `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`
- `verification_skill`: `v4/.agents/skills/verify-routecodex-v4`

`v4/` 子树保留独立局部声明 `v4/.appsdk/project.json` 与 `v4/AGENTS.md`；RouteCodex V2 与 V3 已彻底退役。

## 验证分层

`appsdk verify .` 只证明最小声明、目录、需求和验证 Skill 结构存在，不证明代理真实入口行为。完成判断分为：

1. **治理结构**：`appsdk verify .`、`appsdk verify v4` 与 P0 Agent guard 通过。
2. **静态架构**：`v4-ast-gate`、`table_tool.py check-standard --root v4 --strict`、`table_tool.py audit --root v4 --live --check-code --strict` 与 `chip-netlist build --root v4 --strict --require-registry --enforce-reuse --enforce-zero-branch` 校验芯片注册、表驱动合规与零手写分支纯度。
3. **公开入口**：`npm run verify:empirical`（`bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`）驱动隔离多协议配置、JSON/SSE/WS 转发、Provider 故障切换、工具标记收割与托管热重启。
4. **隔离实证**：`v4/.agents/skills/verify-routecodex-v4/` 的 Launch → Doctor → Drive → Evidence → Cleanup 闭环通过，证据在清理后仍存活。
5. **运行交付**：只有 runtime 变更才需要构建、安装、正式 `rccv4 restart`、health 与同入口 replay。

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