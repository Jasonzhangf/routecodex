# RouteCodex V4 Contract

## P0: 禁止脚本批量替换与 Architecture Guard

- P0 禁止脚本批量替换：严禁用 Python / Node / Perl / sed / awk 等临时脚本、shell loop、正则替换命令、编辑器宏或 transformation script 做跨文件或同一文件多位置的语义批量替换。必须逐文件读取并核实上下文，用 apply_patch hunk 修改；formatter 或 canonical generator 只处理声明的机械生成产物，不得做语义改写。
- P0 控制面 / Architecture Guard：控制面与业务数据面物理隔离；typed control resource / MetadataCenter 控制资源绝不能进入 request/response payload；payload 不得重建控制状态。请求侧 cleanup（request-side cleanup）必须 fail-fast，禁止 silent strip；改动严格限制在对应 handler/SSE/outbound 或 transport/handler/outbound owner。
- P0 模块边界前置：先锁定模块定义、owner、allowed/forbidden paths、相邻调用边和 resource relations 资源关系，再核对方案越界与 diff 越界。功能验证 -> live 闭环 -> code review（code review 最后执行）。

## Scope and AppSDK Governance

- 优先级：用户明确指令 > 最近作用域的 `AGENTS.md`（例如 `v4/AGENTS.md`）> 根 `AGENTS.md` > 全局 AGENTS。Skill 只提供方法、路由和执行约束，不扩大授权。
- 唯一根项目治理声明是 `.appsdk/project.json`。V4 项目级实证验证 Skill 是 `v4/.agents/skills/verify-routecodex-v4/`；治理入口和验证分层见 `docs/agent-routing/50-appsdk-governance.md`。`.appsdk/requirements.json` 是跨任务需求和决策账本。
- 文档导航以 `docs/README.md` 为准；合同在 `AGENTS.md`、`v4/AGENTS.md` 与 `docs/agent-routing/`，V4 架构蓝图在 `v4/docs/architecture/v4-architecture-and-ontology-blueprint.md`，历史记录在 `docs/goals/`、`docs/audits/`、`docs/loops/` 等目录，不自动成为当前合同。
- AppSDK 通用规则沿已安装的 `~/.agents/skills/appsdk-project-governance/SKILL.md`。治理声明或验证路径变化后运行 `appsdk verify .` 与 `appsdk verify v4`；面向用户的 Feature 升级同步更新 `v4/.agents/skills/verify-routecodex-v4/features/` 与隔离证据。

## Project Truth

- RouteCodex V4 is the only active production implementation.
- RouteCodex V2 and RouteCodex V3 are retired completely. Do not retain or restore a V2 or V3 runtime, config reader, migration path, or backup.
- Runtime, routing, protocol projection, provider execution, lifecycle, and CLI live in the `v4/` Rust workspace; the shared table engine crate lives at `crates/appsdk-table-engine`.
- Installed command: `rccv4`. Compatibility shims `rcc` and `routecodex` point to `rccv4`; do not create new runtime or config ownership under them.
- Default authoring file and active local 4444 route config: `~/.rcc/config.toml`; verify with `rccv4 config check -c ~/.rcc/config.toml` and `rccv4 status -c ~/.rcc/config.toml`. Debug samples: `~/.rcc/codex-samples`; locate a failing request by endpoint, port and request ID before replay.

## Transparent Proxy Contract

- 最高优先级：RouteCodex 是透明代理，目标是最大化真实客户端请求与真实 Provider 响应的成功透传。对任何可解析请求或响应，本地校验不得强加比目标协议更窄的规则而拒绝可转发流量。
- 转发全程保留 request、response、tool name、arguments、call ID、history 与配对 tool result；模型生成的非法工具调用和客户端错误结果保持配对进入下一轮，不作为代理生成 502 的理由。
- Provider HTTP 错误与 Provider 业务响应严格区分：前者保留真实状态、头、体和原因到 typed Error chain，按声明策略恢复并在最后合格尝试携带 witness 时投影；后者一旦成为 model/business content，RouteCodex 不做语义审判，不得因模型参数非法而拒绝、压制或改写。
- Inbound 只做完整无损规范化；Relay 改写只归 request/response Chat Process；Direct 改写只归注册 Direct hooks；Outbound 按目标协议 allowlist 机械投影；Compat 只做 provider 私有调整。控制状态只走 typed control resources 或 Error chain，绝不进入业务 payload。
- 完整语义不变量、错误终态、SSE 提交边界、请求准入与 provider 健康条款见 `docs/agent-routing/15-transparent-proxy-contract.md`。该拆页与本节共同构成当前合同；不得用历史 goal/audit 覆盖当前条款。

## Mandatory: Runtime Lifecycle — Only `rcc restart`, Never stop/start

- **禁止把 `rcc stop` + `rcc start`（或 `rcc start --restart`）当作重启手段。** 需要让新构建生效时，只调用一次 `rcc restart`（或 `rcc restart --port <locator-port>`），由**原进程/原 supervisor 在原 session 内**重新拉起 server child。
- 正式 `rccv4 restart`（含兼容入口 `rcc restart`）无需另行人类授权。每次加载新构建只执行一次正式 restart；失败后先查明原因，不盲目重复。禁止自行 spawn `start --restart` 接管。
- `rccv4 stop`、`rccv4 start`（含所有参数及兼容入口）仍须人类明确批准；不得用 stop+start 代替 restart。
- 4444/7777 承载用户与其他 agent 的实时流量。restart 前必须说明预计中断；stop/start 前必须说明中断并取得批准。禁止 `pkill`、`killall`、`kill $(...)`。
- 依据：`docs/loops/runtime-lifecycle/gate-matrix.md`（Blackbox 层）与 `docs/design/server-runtime-lifecycle-ssot.md`（`rcc restart` 第 6、9、10 条）。

## Architecture and Verification

- V4 架构蓝图与 Ontology 封闭规则：`v4/docs/architecture/v4-architecture-and-ontology-blueprint.md` 与 `v4/AGENTS.md`。
- V4 必过静态与实证门禁：
  - `cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins`
  - `cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4`
  - `appsdk verify v4`
  - `python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py check-standard --root v4 --strict`
  - `python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py audit --root v4 --live --check-code --strict`
  - `chip-netlist build --root v4 --strict --require-registry --enforce-reuse --enforce-zero-branch`
  - `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`
- 发布打包：`bash scripts/v4/pack-release.sh`（产出 `rccv4` 及 `rcc`/`routecodex` 符号链接压缩包与 `.sha256`）。
- Git protection: `.githooks/pre-commit` rejects protected-branch commits; `.githooks/pre-push` rejects protected-ref pushes. Bootstrap with `npm run setup:git-main-protection`; verify minimal AppSDK layout with `appsdk verify .` and `appsdk verify v4`. PASS proves Git/layout protection only.

## Evidence and Delivery

- Report source, test, build, install, restart, health, same-entry replay, review, merge, and remote receipt separately. Never infer a later level from an earlier one.
- 完整缺陷合同、Review、PR 合并路径和资源收口见 `docs/agent-routing/60-delivery-lifecycle.md`。
- 只有实际运行态变更才需要构建、安装、正式 restart 与 live replay；纯文档、规则和 Skill 修改只检查受影响内容和引用，不触发生产构建、安装或重启。

## Task Routing

Work under `v4/` must load `v4/AGENTS.md` and `v4/.agents/skills/verify-routecodex-v4/SKILL.md`.

| Need | Read |
| --- | --- |
| V4 architecture & hard rules | `v4/AGENTS.md` |
| V4 ontology & blueprint | `v4/docs/architecture/v4-architecture-and-ontology-blueprint.md` |
| V4 isolated empirical verification | `v4/.agents/skills/verify-routecodex-v4/SKILL.md` |
| docs navigation and document classes | `docs/README.md` |
| AppSDK project governance and verification skill | `docs/agent-routing/50-appsdk-governance.md` |
| completion evidence, DoR/DoD | `docs/agent-routing/05-foundation-contract.md` |
| transparent proxy, error and runtime ownership | `docs/agent-routing/15-transparent-proxy-contract.md` |
| error taxonomy and idempotency contract | `docs/agent-routing/16-error-and-idempotency-contract.md` |
| build/install/restart | `docs/agent-routing/20-build-test-release-routing.md` |
| ordinary tools, hosted search, bounded refill and servertool retirement | `docs/agent-routing/30-servertool-lifecycle-routing.md` |
| task memory | `docs/agent-routing/40-task-memory-routing.md` |
| defect, review, PR merge and resource closeout | `docs/agent-routing/60-delivery-lifecycle.md` |
| worktree root and LayerFS sync | `docs/agent-routing/70-worktree-and-layerfs.md` |
| AppSDK generic governance | installed `~/.agents/skills/appsdk-project-governance/SKILL.md` |

## Worktree and LayerFS Hard Constraints

- 所有 Git 工作树必须建在 `/Volumes/extension/playground/routecodex/` 之下；禁止在 `/tmp`、`/private/tmp` 或 home 盘新建工作树或临时目录；临时目录指向树内 `build-control/temp` 或显式 `RCC_TMP_ROOT`。
- 新 worktree 仅在项目总数 `<= 20` 时创建；复用需显式 owner handoff 且确认无未交付内容；每个工作线一个 writer，不动他人资源或共享 base。
- Git main 由 master 管理；LayerFS publish 前必须通过实际候选上的项目本地 CI；完整同步、回收和残留资源盘点见 `docs/agent-routing/70-worktree-and-layerfs.md` 与 `docs/agent-routing/60-delivery-lifecycle.md`。

## Documentation and Skill Maintenance

- 修改合同、文档或 Skill 时只改唯一真源：政策在 `AGENTS.md`、`v4/AGENTS.md` 或 `docs/agent-routing/`，操作流程在 Skill，细节在对应 reference；不得在多层复制同一规则。
- 项目 Skill 的入口必须保持可路由、可停止、可验证；reference 应为零孤立文件，路由表中的路径必须存在。
- Skill 或文档变更后运行 `appsdk verify .`、`appsdk verify v4`、`node scripts/architecture/verify-agent-p0-payload-control-guard.mjs`、`node scripts/architecture/verify-agent-contract-drift.mjs`，并检查受影响链接和引用；只在触发受管 Chip/表/接线门禁时运行对应构建和 `chip-change-gate`。
