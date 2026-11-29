# RouteCodex V3 全量架构审计与详细改造执行蓝图（供执行 Agent 直接落地）

- **审计与规划日期**：2026-11-28
- **适用代码库**：`/Users/fanzhang/github/routecodex`（生产唯一主线：`v3/` Rust Workspace）
- **文档定位**：本文件为**决策闭环的工程级改造规格书（Execution Blueprint）**。所有架构取舍、模块拆分路径、算子接口签名、目录边界、WebUI 响应式规范与门禁同步动作均已确定，执行 Agent（Antigravity）**无需二次发散设计，严格按阶段（WS-0 至 WS-4）顺序执行并逐阶段通过门禁即可**。

---

## 0. 执行红线与不可违背的项目契约（Hard Guardrails）

开始任何代码修改前，执行 Agent 必须逐条遵守以下硬性约束（源自 `AGENTS.md`、`scripts/ci/repo-sanity.mjs`、`v3/scripts/architecture/verify-v3-module-boundaries.mjs`）：

1. **透明代理最高铁律（Transparent Proxy First）**：
   - RouteCodex 核心职责是最大化真实请求转发与真实响应回传成功率，本地校验只做映射选择与诊断证据记录，**严禁设置窄于目标协议的额外准入拒绝**，严禁把模型产出的非法工具参数判定为 Provider HTTP 错误或本地生成 `502 network_error`。
   - 数据面（Data-plane Payload）与控制面（Control-plane Resources / Typed Error Chain）物理隔离；上游非最终/耗尽 HTTP 错误（含 429）留在内部 Typed Error Chain，耗尽时仅干净终止客户端传输，不向客户端投射上游 HTTP 错误码。
2. **运行时生命周期铁律（严禁 `stop + start`）**：
   - 任何涉及运行态验证的操作，**只允许执行一次 `rccv3 restart -c ~/.rcc/config.toml`（或指定受控端口）**。
   - **绝对禁止**使用 `rcc stop` + `rcc start`、`start --restart`、`pkill`、`killall`、`kill $(...)`；`4444` / `7777` 承载实时流量，`stop`/`start` 未经人类明确授权严禁触碰。
3. **Git 分支、Worktree 与受保护分支规范**：
   - `.githooks/pre-commit` 与 `.githooks/pre-push` 禁止在 `main` 直接提交或推送。
   - 每个改造阶段（Workstream）必须在基于最新 `origin/main` 创建的独立 Issue Git Worktree 与分支中执行（全项目总 Worktree 数 `<= 20`），严禁将多个独立主题混在同一脏工作树中强改。
4. **文件系统门禁红线（`npm run verify:repo-sanity` & `verify-repository-filesystem-governance.mjs`）**：
   - **严禁创建以下被门禁拉黑的路径**：`tools/`、`docs/archive/`、`deprecated/`、`src/`、`bin/`、`replay/`、`verified-configs/`、`samples/`、`configsamples/`、根目录 `webui/`、任何 `.bak` 文件或任意未纳入 `.gitignore` 且未 `git add` 的未跟踪文件（`checkUntrackedNotIgnored` 会直接报错退出）。
   - 修改根目录 `package.json` 时，必须同步保持根目录 `package-lock.json` 中 `packages[""].name` 与 `packages[""].version` 一致（`checkRootPackageLock` 强校验）。
   - `docs/architecture/repository-filesystem-module-registry.yml` 中声明的 `requiredOwnedPaths`（含 `.gitignore`、`scripts/ci/repo-sanity.mjs`、`v3/README.md`、`v3/fixtures`、`docs/audits/repository-root-layout-v3-v2-audit.md`、`docs/goals/repository-root-retirement-v4-v3-integration-plan.md`）不得误删或忽略。
5. **V3 模块边界与架构图强一致性红线（`npm run verify:v3-module-boundaries`）**：
   - `v3/crates/` 下**每一个 `.rs` 与 `Cargo.toml` 文件**必须在 `docs/architecture/v3-runtime-module-registry.yml` 中有**唯一（`owners.length === 1`）**的 `owned_paths` 归属，且对应 `owner_feature_id` 必须存在于 `docs/architecture/v3-function-map.yml`。任何拆分/新建 crate 或目录的操作，必须**同提交原子更新**以下架构真源并重渲染派生文档：
     - `docs/architecture/v3-runtime-module-registry.yml`
     - `docs/architecture/v3-build-tool-module-registry.yml`
     - `docs/architecture/v3-function-map.yml`
     - `docs/architecture/v3-resource-operation-map.yml`
     - `docs/architecture/v3-mainline-call-map.yml`
     - `docs/architecture/v3-verification-map.yml`
     - 执行 `npm run render:v3-mainline-caller-flow` 与 `npm run verify:v3-architecture-ci` 确保零漂移。
   - **禁止的 Crate 依赖边**：`routecodex-v3-server`、`routecodex-v3-cli`、`routecodex-v3-virtual-router` 的 `[dependencies]` **严禁依赖** `routecodex-v3-provider-responses`。
   - **Responses Direct 唯一 Owner 锁**：`v3/crates/routecodex-v3-runtime/src/kernel.rs` 中的 `execute_v3_responses_direct_runtime_kernel_core_resident` 必须保持直接调用 `crate::hooks::responses_direct_prepare_before_send`（位于 `hooks.rs`，且保留 `fn register_responses_direct_hooks`），严禁为 `Responses` 新增任何 `impl V3DirectProtocolCodec`。

---

## 1. 现状审计量化基线（Verified Codebase Baseline）

### 1.1 超大“上帝文件（God Files）”与职责过载盘点

| 排名 | 文件路径 | 当前体积 | 核心病灶诊断 |
| --- | --- | --- | --- |
| 1 | `v3/crates/routecodex-v3-runtime/src/hub_v1/relay_runtime_core.rs` | 134.2 KB | Relay 核心调度与细碎协议分支缠绕，且与 4 套协议各自的 `*_relay_runtime*.rs` 重复编排 |
| 2 | `v3/crates/routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs` | 130.2 KB | 响应侧 Chat Process 治理逻辑堆积在单文件（另配 63.9 KB 内联测试文件） |
| 3 | `v3/crates/routecodex-v3-server/src/webui_observability.rs` | 130.0 KB | 本应属于 `routecodex-v3-admin` 管理面的可观测性查询/聚合塞在传输层 `server` crate 中（另配 47.8 KB 测试） |
| 4 | `v3/crates/routecodex-v3-runtime/src/direct_response_hooks_dsml.rs` | 115.6 KB | DSML 与工具标记提取全塞在单文件（另配 44.8 KB `tool_markup_parser.rs`） |
| 5 | `v3/crates/routecodex-v3-runtime/src/shared.rs` | 105.4 KB | 典型的“万能杂物间（shared.rs）”，跨阶段公共辅助函数无边界堆积 |
| 6 | `v3/crates/routecodex-v3-runtime/src/hub_v1/provider_sse_json_codec.rs` | 104.9 KB | 多协议上游 SSE 转 JSON 汇聚逻辑集中于单巨石文件 |
| 7 | `v3/admin-webui/app/views/usage.js` | 104.8 KB | **前端单 JS 文件突破 105 KB**：请求表、统计图、冷却池、SSE 实时流、弹窗、CSV/TSV 导出全写在一个原生 DOM 脚本中 |
| 8 | `v3/crates/routecodex-v3-provider-responses/src/health.rs` | 100.9 KB | Provider 健康状态存储与冷却规则混写，且与 `runtime` 下 89.0 KB 的 `provider_failure_runtime_policy.rs` 双头维护 |
| 9 | `v3/crates/routecodex-v3-server/src/lib.rs` | 90.4 KB | Server 根文件过大，且同目录还有 `endpoint_handlers.rs`（73.0 KB）、`frame_builders.rs`（61.0 KB）、`live_snapshot.rs`（61.0 KB）、`restart_handoff.rs`（50.4 KB） |
| 10 | `v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy.rs` | 89.0 KB | 错误恢复、会话冷却、候选切换策略分支庞杂（另配 41.5 KB `*_health.rs` 与 41.0 KB `provider_action_gate.rs`） |
| 11 | `v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_runtime_inner.rs` | 88.3 KB | Responses Relay 专属内层运行循环（外加 70.1 KB `responses_relay_runtime.rs`、68.1 KB `openai_chat_relay_runtime.rs`、58.8 KB `gemini_relay_runtime.rs`、79.3 KB `anthropic_relay_runtime*.rs`） |
| 12 | `v3/crates/routecodex-v3-runtime/src/kernel.rs` | 84.4 KB | 常驻内核混杂执行调度与部分协议细节（另配 76.6 KB `nodes.rs`、54.4 KB `hooks.rs`） |
| 13 | `v3/crates/routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs` | 79.6 KB | 各网关私有请求兼容补丁集中堆叠，未完全表驱动化 |
| 14 | `v3/crates/routecodex-v3-provider-responses/src/transport.rs` | 75.2 KB | HTTP/SSE/WS 传输细节与超时/重连混排（另配 64.7 KB `adaptive_concurrency.rs`、50.6 KB `wire.rs`） |
| 15 | `v3/admin-webui/app/views/providers.js` | 57.8 KB | Provider 列表、向导、Probe 阶梯、Patrol 巡检、批量导入全挤在单视图脚本中 |

### 1.2 契约与实现漂移（高优消融点）

1. **全局死代码屏蔽**：`v3/Cargo.toml` 设置了 `[workspace.lints.rust] dead_code = "allow"`，导致 18 个 crate 内部的废弃函数、旧结构体与未接线分支完全不触发编译器告警。
2. **准入控制与后台探测历史残留**：`AGENTS.md` 已明确规定 *"Request admission imposes no limits. Remove business capacity and adaptive concurrency gates, business leases, FIFO permits, capability admission and Server/session admission"* 以及 *"Automatic cooldown recovery sends no standalone provider request"*，但代码库仍残留：
   - `v3/crates/routecodex-v3-provider-responses/src/adaptive_concurrency.rs`（64.7 KB）、`transport_admission.rs`（9.3 KB）、`probe.rs`（9.5 KB）、`probe_backoff.rs`（4.4 KB）、`provider_cooldown_probe.rs`（3.3 KB）
   - `v3/crates/routecodex-v3-runtime/src/provider_probe_fairness_tests.rs`（**0 字节空文件**）、`provider_failure_global_probe.rs`（11.9 KB）、`provider_probe_lifecycle.rs`（19.2 KB）、`provider_precool_hold.rs`（17.7 KB）
   - `v3/crates/routecodex-v3-server/src/session_admission.rs`（10.1 KB）、`aggregate_probe_lifecycle.rs`（18.7 KB）
3. **根目录 V2 TS/Express 僵尸壳与安装脚本缺陷**：
   - `tsconfig.json` 仍指向已物理删除且被 `repo-sanity.mjs` 禁止恢复的 `./src` 目录，并保留 `.bak` 排除项；`eslint.config.js` 及根 `package.json` 中的 `lint`、`format:*`、`duplication:*` 均指向不存在的 `src/`。
   - 根 `package.json` 仍声明 22 个 V2 运行时依赖（`express`、`socket.io`、`@ai-sdk/*`、`lmstudio`、`rcc-*` 等）。
   - `scripts/install-global.sh` 与 `scripts/install-release.sh` 仍默认指向 `~/.rcc/config.v3.toml`（唯一真源实为 `~/.rcc/config.toml`）。
4. **目录拓扑混杂**：
   - `v3/crates/routecodex-v3-runtime/src/hub_v1/` 单目录平铺 **110 个条目**（甚至混入静态文档 `claude_code_system_prompt.md`）。
   - `v3/admin-webui/` 根目录将 5 个 `.html` 页面与 9 个 `*-smoke.mjs` 测试脚本平铺混放。
5. **Admin WebUI 体验与响应式短板**：
   - **移动端（`<= 768px`）首屏折叠严重**：`styles.css` 在 `<= 860px` 将侧栏变为顶部横向滚动条，叠加非吸顶 Header、筛选栏与工具栏后，手机首屏几乎看不到实质业务数据；按钮触控高度（`26px–32px`）低于移动端 `44px` 人机标准；宽表（10 列 Provider Usage、多列 Requests）在小屏只能横向拖拽。
   - **核心运维态势割裂**：首页 `index.html`（`dashboard.js`）仅每 10 秒用 `innerHTML = ""` 全量擦除重绘粗粒度计数，**完全看不到当前冷却中的 Key、`score_milli` 429 降权水位、连续失败 Streak 预警或实时流数量**（必须点进 `Requests -> Cooldown` 三级子页才能看到冷却池）。
   - **高危操作无防误触护栏**：`index.html` 与 `providers.html` 顶栏右侧主按钮 `#reload-btn` 单击直接触发 `POST /api/reload`，无任何二次确认弹窗（而 `deploy.html` 才有确认弹窗），手机端极易误触。

---

## 2. 分阶段详细改造执行计划（Workstreams WS-0 ~ WS-4）

> **执行原则**：每个阶段独立创建一个语义清晰的分支/PR，严格跑通本阶段指定的门禁后再进入下一阶段；**绝不跨阶段大爆炸式盲改**。

---

### WS-0：工作线初始化与基线快照（Pre-flight Setup）

1. **创建受控 Issue Worktree**：
   - 依据 `AGENTS.md`（AppSDK intake/dedup 流程与 Git Worktree 规范），从最新 `origin/main` 创建独立工作树（确认总 worktree 数 `<= 20`）。
2. **归档本蓝图文档（可选纳入版本控制）**：
   - 在新建的 Issue 分支中，将 `.agent-collab/handoff/2026-11-28-v3-audit-and-execution-blueprint.md` 复制到 `docs/audits/2026-11-28-v3-audit-and-execution-blueprint.md` 并执行 `git add`（切勿在不 `git add` 的情况下留置未忽略文件，否则触发 `repo-sanity.mjs`）。
3. **跑通未修改前的基线门禁**：
   ```bash
   npm run verify:repo-sanity
   npm run verify:v3-module-boundaries
   npm run verify:v3-architecture-ci
   npm run verify:webui-smoke
   ```

---

### WS-1：仓库净仓、根目录 V2 消融与脚本门禁收敛（Zero-Runtime-Risk Cleanup）

**目标**：在不触碰 V3 Rust 核心语义的前提下，清除 V2 僵尸配置/依赖、修复安装路径缺陷、整合碎片化门禁包装脚本。

#### Step 1.1：修复安装脚本配置路径缺陷
- **目标文件**：
  - `scripts/install-global.sh`
  - `scripts/install-release.sh`
  - `README.md`（同步移除“该安装脚本路径缺陷由 `a9af206` 跟踪，尚未修复”的过期说明）
- **具体修改**：
  - 将默认配置路径 `~/.rcc/config.v3.toml` 统一修正为 `~/.rcc/config.toml`（若脚本支持检测用户已有文件，仅在显式传入 `-c` 时使用用户指定路径，默认落点严格对齐 `~/.rcc/config.toml`）。
  - 注意遵守 `repo-sanity.mjs` 中 `checkRootWriteSources()` 的既有约束（严禁在 `install-global.sh` 中引入 `$INSTALL_BUILD_ROOT/.install-pack`）。

#### Step 1.2：清理根目录 V2 TS/ESLint 僵尸文件与无消费者依赖
- **前置消费者核查（必做）**：
  - 全仓检索 `tsconfig.json`、`eslint.config.js`、`sharedmodule/llmswitch-core` 在 `scripts/`、`tests/`、`v3/`、`.github/workflows/`、`docs/architecture/*.yml` 中的引用。
- **具体修改**：
  1. 若核查无活跃门禁引用，物理删除根目录 `tsconfig.json` 与 `eslint.config.js`。
  2. 清理根目录 `package.json`：
     - 移除指向已删除 `src/` 的失效脚本：`build:watch`、`lint`、`lint:fix`、`lint:strict`、`format:check`、`format:fix`、`duplication:check`、`complexity:check`、`license:check`。
     - 盘点 `dependencies` 与 `devDependencies`：保留根级门禁脚本实际 `import` 的包（如 `yaml` 等，确保在根 `dependencies`/`devDependencies` 明确声明），移除纯 V2 运行时遗留包（`express`、`cors`、`helmet`、`socket.io`、`@types/socket.io`、`@types/express`、`@types/cors`、`@ai-sdk/anthropic`、`@ai-sdk/openai`、`@anthropic-ai/sdk`、`@lmstudio/sdk`、`lmstudio`、`@radix-ui/react-switch`、`ai`、`openai`、`rcc-basemodule`、`rcc-debugcenter`、`rcc-errorhandling`）。
     - 针对 `sharedmodule/llmswitch-core`：逐一核查 `scripts/pack-mode.mjs`、`scripts/verify-*.mjs`、`scripts/tests/unified-hub-shadow-regression.mjs` 是否仍调用它。若某脚本纯属退役 V2 测试，连同该脚本一起按 owner 消融；若仍有活跃对比测试依赖，则在文档中明确标注其唯一测试消费者，否则连同 `sharedmodule/` 一并退役。
     - **关键**：更新根 `package.json` 后，同步更新根 `package-lock.json`，确保 `node scripts/ci/repo-sanity.mjs` 中 `checkRootPackageLock()` 通过。
  3. 统一根 `package.json` 中的 Cargo 测试包装器路径：当前混用了 `node scripts/run-v3-cargo-test.mjs` 与 `node v3/scripts/run-v3-cargo-test.mjs`，统一收敛指向 `v3/scripts/run-v3-cargo-test.mjs`（根目录仅保留薄转发 shim 或统一改为 `--prefix v3` 调用）。

#### Step 1.3：清理空文件、构建临时残留与前端测试脚本混放
- 删除 0 字节空文件：`v3/crates/routecodex-v3-runtime/src/provider_probe_fairness_tests.rs`（同步移除 `lib.rs` 中若有的空 `mod` 声明）。
- 清理本地构建临时备份：`v3/build-control/temp/` 下的陈旧 `rcc-admin-onboarding-*` 临时目录。
- 将 `v3/admin-webui/` 根目录下混放的 9 个冒烟测试脚本迁入新建子目录 `v3/admin-webui/tests/`：
  - `deploy-page-smoke.mjs`、`providers-onboarding-smoke.mjs`、`providers-patrol-draft-smoke.mjs`、`records-error-terminal-status-smoke.mjs`、`records-network-facet-smoke.mjs`、`records-status-origin-smoke.mjs`、`requests-filter-smoke.mjs`、`requests-usage-layout-smoke.mjs`、`routes-active-keys-smoke.mjs`、`routes-reload-smoke.mjs`（共 10 个 `*-smoke.mjs`）。
  - 同步更新 `v3/package.json` 中的 `verify:webui-smoke` 等引用路径，以及 `docs/architecture/v3-build-tool-module-registry.yml` / `v3-verification-map.yml` 中的脚本路径声明。

#### Step 1.4：收敛碎片化静态门禁引擎（保持 `scripts/architecture/` 目录，严禁新建 `tools/`）
- 在 `v3/scripts/architecture/` 下新增统一的规则执行器 `run-declarative-gates.mjs`（读取 JSON/YAML 规则清单批量运行检查并汇总报告），将散落的同构 AST/子串扫描脚本逐步收敛为配置条目，同时保留 `v3/package.json` 中被 `v3-verification-map.yml` 绑定的入口命令名（内部委托给统一执行器），做到对 CI 零破坏、对维护减负 70%。

**WS-1 验收门禁**：
```bash
npm run verify:repo-sanity
npm run verify:v3-architecture-ci
npm run verify:webui-smoke
npm run test:v3-cli-distribution
```

---

### WS-2：死代码显性化、违约准入残留消融与 Server/Admin 物理剥离

**目标**：移除违背 `AGENTS.md` 透明代理无准入限制契约的历史代码，解除全局 `dead_code = "allow"` 遮蔽，并将 130 KB 的可观测性巨石从 `routecodex-v3-server` 剥离至 `routecodex-v3-admin`。

#### Step 2.1：分 Crate 移除全局 `dead_code = "allow"` 并消融废弃代码
- **目标文件**：`v3/Cargo.toml` 及各成员 crate 的 `src/lib.rs`。
- **具体操作**：
  1. 先在独立叶子 crate（`provider-compat-core`、`routecodex-v3-error`、`routecodex-v3-debug`、`routecodex-v3-route-classifier`、`routecodex-v3-virtual-router`、`routecodex-v3-target`、`routecodex-v3-sse`、`routecodex-v3-oauth`、`routecodex-v3-config`）开启 `#![warn(dead_code)]`，删除所有无任何运行时或公共 API 消费的死函数/死结构体，最后移除 `v3/Cargo.toml` 顶层的 `dead_code = "allow"`。
  2. **按契约消融准入与自动探测历史包袱**（严格对照 `AGENTS.md` Semantic Invariants）：
     - 核查并消融 `v3/crates/routecodex-v3-provider-responses/src/adaptive_concurrency.rs`（64.7 KB）与 `transport_admission.rs`（9.3 KB）中残留的自适应并发门限、业务容量租约（leases / FIFO permits），仅保留真实的传输层连接/超时/字节内存记账。
     - 核查 `v3/crates/routecodex-v3-server/src/session_admission.rs`（10.1 KB）：确保不存在阻塞或拒绝合法请求的会话准入门限（仅保留必要的只读会话标识绑定或按契约彻底消融冗余门控；同步核对 `verify:v3-responses-session-admission` 契约要求——该门禁正是为了锁死“无会话准入阻塞”，务必以门禁断言为准保留薄证明面并删去历史死分支）。
     - 核查后台独立自动探测相关模块（`probe.rs`、`probe_backoff.rs`、`provider_cooldown_probe.rs`、`provider_failure_global_probe.rs`、`provider_probe_lifecycle.rs`、`aggregate_probe_lifecycle.rs`）：
       - **必须保留**：WebUI/Admin 算子显式发起的单次付费诊断（`allow_paid_diagnostic = true` -> `diagnose_provider_once`）以及基于下一次真实业务请求触发的冷却恢复状态位（`trigger_probe_now_for_interface` 仅推进 trial cadence，不主动发包）。
       - **必须消融**：任何未经业务请求驱动而自行向 Provider 发送独立探测包的历史后台循环或残留死代码。

#### Step 2.2：将 `webui_observability.rs`（130 KB）从 `server` 剥离并模块化
- **现状痛点**：`webui_observability_endpoints.rs` 顶部注释已写明观测落盘已迁至 per-listener JSONL 文件、由 Admin 直接读取，但 `v3/crates/routecodex-v3-server/src/webui_observability.rs`（130 KB）仍留在 `server` 中。
- **目标结构**：
  1. 在 `v3/crates/routecodex-v3-server/src/` 中**仅保留**：
     - 轻量的非阻塞事件落盘通道（接收 Runtime 产出的强类型观测事件并异步追加写入有界 JSONL 队列，符合 `v3-runtime-module-registry.yml` 中 `v3.server` 的 `enqueue bounded persistence records without blocking request control` 职责）。
     - `webui_observability_endpoints.rs` 中的 4 个 Loopback 内存健康控制端点（`GET/POST /_routecodex/health/cooldown-pool`、`/add`、`/probe`）。
  2. 将面向 WebUI 的 JSONL 解析、多维筛选（Status / Provider / Port / Timezone / Calendar range）、分页排序、Usage 统计聚合、CSV/TSV 视图 DTO 全部迁移并拆解到 `v3/crates/routecodex-v3-admin/src/observability/` 子目录下（单文件严格控制在 `< 15 KB / 450 行`）：
     ```text
     v3/crates/routecodex-v3-admin/src/observability/
     ├── mod.rs              # 对外暴露给 Admin HTTP/SSE 路由的只读服务门面
     ├── dto.rs              # 前后端共享的强类型响应结构（Overview, RecordRow, AttemptStep, CooldownView, StatsBucket）
     ├── jsonl_reader.rs     # 增量游标与多端口 JSONL 文件流式读取器
     ├── filter_sort.rs      # 多维过滤（端口/协议/Direct-Relay/错误源/时间窗）与稳定排序
     ├── aggregations.rs     # 按日/周/月 Token、缓存命中率、Provider 维度统计聚合
     └── live_stream.rs      # SSE / WebSocket 增量推送广播器（替代前端高频全量轮询）
     ```
  3. 同样将 `v3/crates/routecodex-v3-server/src/` 中其余超 50 KB 的大文件按职责内聚拆分子模块：
     - `frame_builders.rs`（61 KB） -> `frames/{mod.rs, sse_frames.rs, ws_frames.rs, http_json.rs}`
     - `endpoint_handlers.rs`（73 KB） -> `handlers/{mod.rs, chat_completions.rs, responses.rs, anthropic_messages.rs, gemini.rs, health_meta.rs}`
     - 同步更新 `docs/architecture/v3-runtime-module-registry.yml`、`v3-function-map.yml`、`v3-mainline-call-map.yml` 中涉及的文件锚点。

**WS-2 验收门禁**：
```bash
npm run verify:v3-module-boundaries
npm run verify:v3-execution-control-payload-architecture
npm run verify:v3-architecture-ci
npm run test:v3-workspace
npm run verify:webui-smoke
```

---

### WS-3：「固定骨架 + 纯算子 Operator + 声明式配置」核心重构

**目标**：消除跨协议重复运行循环与跨 Crate 散落的状态机，真正实现「Skeleton 锁死拓扑与读写权限 + Operator 纯函数可组合 + Config 编译期生成静态策略表」。

#### Step 3.1：控制面健康度与队列调度「纯状态转移算子化」
- **解决痛点**：当前 429 降权、5xx 10 连败冷却、401/402/403 5 连败冷却、Active-Key 4 连败队列 hold/tail、尾候选豁免逻辑分散在 `routecodex-v3-provider-responses/src/health.rs`（100.9 KB）与 `routecodex-v3-runtime/src/provider_failure_runtime_policy*.rs`（130+ KB）。
- **重构落地规格**：
  1. 在 `routecodex-v3-error`（或新建受注册表纳管的纯策略模块，注意遵守 `virtual-router` / `server` / `cli` 不依赖 `provider-responses` 的红线）提炼**零 I/O、零锁的纯状态机算子**：
     ```rust
     pub struct IdentityPolicyInput<'a> {
         pub now_ms: u64,
         pub is_final_or_sole_candidate: bool,
         pub has_untried_normal_successor: bool,
         pub current_health: &'a IdentityHealthState,
         pub current_queue: &'a ActiveKeyQueueState,
         pub outcome: &'a TypedAttemptOutcome,
         pub policy: &'a CompiledHealthAndQueuePolicy,
     }

     pub struct IdentityPolicyDecision {
         pub next_health: IdentityHealthState,
         pub next_queue: ActiveKeyQueueState,
         pub candidate_action: CandidateAction, // Accept | SwitchNext | Delay2sThenSwitch | ExhaustedTerminateTransport
         pub diagnostic_event: Option<PolicyDiagnosticEvent>,
     }

     pub fn evaluate_identity_policy(input: IdentityPolicyInput<'_>) -> IdentityPolicyDecision
     ```
  2. 将所有魔法数收敛入 `routecodex-v3-config` 编译产出的 `CompiledHealthAndQueuePolicy`（支持默认标准值，由配置 Schema 强校验）：
     - `rate_limit_429_score_delta_milli: i32`（`<= -30`）、`success_recovery_delta_milli: i32`（`+25`）、`score_clamp_milli: (u16, u16)`（`[10, 150]`）、`rate_limit_cooldown_cap_ms: u64`（`<= 60_000`，默认短冷却 `15_000`）。
     - `recoverable_5xx_streak_threshold: u8`（`10` -> `3_600_000 ms`）。
     - `auth_quota_401_402_403_streak_threshold: u8`（`5` -> `3_600_000 ms`）。
     - `active_key_failure_streak_threshold: u8`（`4` -> 队列 hold/tail 迁移并失效会话偏好）。
     - `remote_sse_first_frame_max_ms: u64`（编译期强制 `<= 120_000`，仅 `local = true` 豁免）。
     - `same_session_consecutive_error_delay_ms: u64`（`2_000`）。
  3. `provider-responses/src/health.rs` 瘦身为纯内存状态容器 + 有界异步持久化队列（`< 25 KB`），只负责应用 `IdentityPolicyDecision` 产出的 `next_health`；`target` 只负责应用 `next_queue`。

#### Step 3.2：`hub_v1/`（110 个平铺文件）层次化重组与统一 Relay 骨架
- **解决痛点**：`v3/crates/routecodex-v3-runtime/src/hub_v1/` 平铺了 110 个文件，且存在 `responses_relay_runtime.rs`、`openai_chat_relay_runtime.rs`、`anthropic_relay_runtime.rs`、`gemini_relay_runtime.rs` 四套重复的运行骨架。
- **前置门禁检查**：先阅读 `v3/package.json` 中 `verify:v3-hub-v1-node-file-topology` 对应的脚本，保持其要求的阶段节点入口文件（如 `req_inbound_01_client_raw.rs`、`req_inbound_02_normalized.rs`、`req_chat_process_04_governed.rs`、`req_execution_05_planned.rs`、`req_target_06_resolved.rs`、`req_outbound_07_provider_semantic.rs`、`provider_req_compat_06_provider_compat.rs`、`provider_req_outbound_08_wire_payload.rs`、`provider_req_outbound_09_transport_request.rs`、`provider_resp_inbound_01_raw.rs`、`resp_inbound_02_normalized.rs`、`resp_chat_process_03_governed.rs`、`resp_outbound_05_client_semantic.rs`、`server_resp_outbound_06_client_frame.rs`）作为**清晰的阶段薄门面（Thin Stage Facades，每个 `< 150 行`）**，将具体实现按领域收拢至分层子目录：
  ```text
  v3/crates/routecodex-v3-runtime/src/hub_v1/
  ├── skeleton/                  # 统一 Relay 固定骨架（单次编排四协议通用生命周期，消灭四份重复 *_relay_runtime）
  ├── codecs/                    # 纯协议无损编解码算子（仅做标准化与扩展字段携带，零业务过滤）
  │   ├── openai_chat/
  │   ├── openai_responses/
  │   ├── anthropic_messages/
  │   └── gemini/
  ├── operators/                 # 纯数据面/受控资源算子
  │   ├── chat_process_req/      # 请求侧工具/历史/续写恢复算子链
  │   ├── chat_process_resp/     # 拆解原 130KB resp_chat_process_03_governed.rs（工具收割、密文保真、终态判定）
  │   ├── outbound_project/      # 基于声明式 Allowlist 表的机械字段投影算子 + 未映射字段本地告警记录器
  │   └── provider_compat/       # 拆解原 79.6KB provider_req_compat_06（按网关 Profile 查表执行的纯变换算子）
  ├── sse_trees/                 # 各协议 SSE 事件树组装器与 provider_sse_json_codec 分拆
  └── assets/                    # 移入 claude_code_system_prompt.md 等静态提示词资源（禁止与 .rs 混放）
  ```
- **用 Rust 类型固化数据面改写权限**：
  - 定义 `LosslessEnvelope<CanonicalChat, ProtocolExtensions>`：
    - `InboundCodecOperator::normalize(raw: Value) -> Result<LosslessEnvelope, TypedInboundError>`（无损保留未知字段进 `ProtocolExtensions`）。
    - 仅 `ChatProcessReqOperator` / `ChatProcessRespOperator`（Relay 模式）与 `DirectHookOperator`（Direct 模式，注意保留 `kernel.rs -> hooks::responses_direct_prepare_before_send` 绑定！）拥有 `&mut LosslessEnvelope` 签名。
    - `OutboundProjectOperator::project(&LosslessEnvelope, &CompiledAllowlistSpec) -> (ProviderWirePayload, Vec<UnmappedFieldWarning>)`：未命中 allowlist 的合法业务字段仅生成本地 `UnmappedFieldWarning` 诊断并从 wire 省略，绝不触发重选或失败。
- **推进 DAGPipe 剩余 7/20 节点收口**：
  - 按 `docs/architecture/dagpipe/README.md` 规范，每次推进 1 个模块并留存证据，优先补齐 `REQ02`（`inverse_project_client_response` hosted path）与剩余 Error 节点（Direct、disconnect、target-origin `Err01`）的 `operation_runner` 接线。

#### Step 3.3：拆解 `shared.rs`（105 KB）与 `direct_response_hooks_dsml.rs`（115 KB）
- 将 `routecodex-v3-runtime/src/shared.rs` 按真实归属拆分回 `protocol_helpers`、`cipher_provenance`、`tool_call_pairing`、`stream_idle_budget`，彻底删除笼统的 `shared.rs`。
- 将 `direct_response_hooks_dsml.rs` 与 `tool_markup_parser.rs` 收敛为独立的无状态 `tool_markup_harvest` 算子子模块（词法扫描 `lexer.rs`、语法提取 `harvest.rs`、完整性校验 `completeness.rs`）。

#### Step 3.4：明确 `v4/` 边界（不混线、可复用算子契约反哺）
- 遵循 `docs/goals/repository-root-retirement-v4-v3-integration-plan.md`：不在本次改造中将未接线的 `v4/` 混入生产路径；仅参考 `routecodex-v4-skeleton` / `routecodex-v4-plugin-contract` 中有益的算子元数据声明思想反哺 `v3/crates/routecodex-v3-runtime/src/operation_runner/operators/`，确保 `npm run verify:v4` 保持独立通过。

**WS-3 验收门禁**：
```bash
npm run verify:v3-architecture-ci
npm run verify:v3-hub-v1-node-file-topology
npm run verify:v3-normalization-payload-logic-boundary
npm run verify:v3-protocol-conversion-field-parity-ci
npm run verify:v3-operation-runner-dagpipe
npm run test:v3-workspace
```

---

### WS-4：Admin WebUI 现代化视觉、双端自适应与「3 秒排障」全面升级

**目标**：在不引入臃肿前端打包框架（保持零外部运行时 CDN 依赖、支持离线内嵌托管契约）的前提下，将 `v3/admin-webui/` 重构为模块化、双主题、手机/桌面原生自适应、3 秒直达根因的现代开发者级控制台。

#### Step 4.1：前端目录模块化拆解（消灭 105 KB `usage.js` 与 HTML 内联样式）
- 将 `v3/admin-webui/` 重组为以下清晰结构（同步更新 `app.embedded.txt` 或嵌入清单及 `routecodex-v3-admin` 静态资源路由）：
  ```text
  v3/admin-webui/
  ├── index.html                   # Overview 全景态势台
  ├── requests.html                # 请求轨迹、尝试瀑布流、统计与冷却池（移除 250 行内联 <style>）
  ├── providers.html               # Provider 资产、健康水位、向导与巡检
  ├── routes.html                  # 路由池、Tier 优先级与权重编排
  ├── deploy.html                  # 环境自检、Doctor 与安全生命周期管控（移除内联 <style>）
  ├── vendor/
  │   └── ambient.css
  ├── styles/
  │   ├── tokens.css               # 暗色（默认 Slate Console）+ 亮色（Crisp Daylight）双主题语义变量、断点与字阶
  │   ├── shell.css                # 桌面可折叠侧栏 + 手机底部毛玻璃 Tab 栏 + Sticky 顶栏 + 全局脉搏条
  │   ├── components.css           # 卡片、徽章、进度条、命令面板（Cmd+K）、安全确认弹窗、抽屉/Bottom Sheet
  │   ├── responsive-cards.css     # 移动端表格自动降级卡片流样式（Requests / Cooldown / Providers / Ports）
  │   └── views/                   # 页面专属样式（usage.css, routes.css, providers.css, deploy.css）
  ├── styles.css                   # 汇总入口（@import 上述模块，保持 HTML 单链接兼容）
  ├── app/
  │   ├── core.js                  # API、Token、防抖、Keyed DOM 局部更新辅助（替代全量 innerHTML="" 闪烁）
  │   ├── shell.js                 # 响应式导航壳、Global Pulse 态势条、主题切换、Cmd+K 快速跳转、安全 Reload 确认弹窗
  │   ├── drawer.js                # 桌面右侧滑出面板 / 手机底部上滑 Bottom Sheet 自适应容器
  │   ├── charts.js                # 响应式 SVG 微折线图（Sparkline）、柱状图与环形图（带 Tooltip）
  │   ├── form.js & probe.js
  │   └── views/
  │       ├── dashboard.js         # 重构后的全景态势页
  │       ├── usage/               # 拆解原 105KB usage.js 为 6 个高内聚模块（每个 < 20KB）
  │       │   ├── index.js
  │       │   ├── state-filter.js
  │       │   ├── requests-view.js # 桌面可调宽表格 + 手机紧凑卡片双视图渲染
  │       │   ├── attempt-modal.js # 请求重选时间轴瀑布流 + 样本定位一键复制
  │       │   ├── stats-view.js
  │       │   └── cooldown-view.js # 冷却倒计时、手动加减冷却与 Trial-Ready 状态面板
  │       ├── providers/           # 拆解原 58KB providers.js（inventory.js, wizard.js, patrol.js, bulk-import.js）
  │       ├── routes.js
  │       └── deploy.js
  └── tests/                       # 集中存放全部 *-smoke.mjs 冒烟测试（确保现有 DOM 契约钩子兼容或同步演进）
  ```

#### Step 4.2：现代化信息架构设计（「3 秒定位问题」四大升级）
1. **全站共享「Global Pulse 顶部态势条」（由 `shell.js` 注入）**：
   - 在每个页面 Header 下方或顶栏内紧凑展示实时关键指标胶囊：
     - **监听端口状态胶囊**：如 `:4444 UP`、`:5555 UP`（若存在构建版本漂移 `build drift` 直接高亮琥珀/红色角标）。
     - **活跃冷却 / 降权告警胶囊**：实时显示当前处于 Cooldown 或 `score_milli < 100` 的 Identity 数量，点击直接跳至冷却详情或滑出快速抽屉（解决原先首页看不到任何当前冷却的问题）。
     - **实时连接状态指示器**：显示 `Live SSE` / `Polling 10s` 状态点与最后刷新时间戳。
2. **首页 Dashboard 升级为高密度 Bento 运维驾驶舱（`index.html` + `dashboard.js`）**：
   - **KPI 指标卡带趋势**：在原有 6 张卡片基础上补充近 15 分钟请求/错误 **内联 SVG Sparkline**，并将颜色严格按语义分层（正常态克制中性色，降权/排队琥珀色，断连/耗尽珊瑚红）。
   - **新增「Active Cooldowns & Degraded Keys」实时速览面板**：直接在首页展示当前正在冷却或 429 降权的 `Listener · Provider · Model · Key`，配动态倒计时（区分 `429 短冷却 <=60s`、`1h 熔断`、`Trial-Ready 待验证`）和 **`score_milli` `[10..150]` 视觉水位条**，无需跳转三级菜单即可一眼锁定异常上游。
   - **保留并优化局部刷新**：用按 `key` 比对的增量 DOM 更新替代 `cards.innerHTML = ""` 全量清空重绘，杜绝每 10 秒卡片闪烁与键盘焦点丢失。
3. **请求详情升级为「Attempt 重选瀑布流 + 样本一键排障」（`usage/attempt-modal.js`）**：
   - 针对透明代理“内部切换不对外报错”的特性，点开任一请求时，顶部以直观的**步骤瀑布流（Step Waterfall）**呈现每一次上游尝试：
     - `Attempt #1` -> `providerA · key1` -> `[HTTP 429, TTFT 320ms, 内部切换, score -30]`
     - `Attempt #2` -> `providerB · key2` -> `[Direct SSE 200, TTFT 890ms / 120s 预算条, 完成]`
   - 显式展示 **Outbound 未映射字段诊断告警**（若有）以及 **`~/.rcc/codex-samples` 唯一定位三元组（Endpoint / Port / Request ID）**，提供 **「复制回放排障命令 / 复制 Request ID」一键按钮**。
4. **高危操作防误触护栏 + 全局快速检索（`Cmd+K` / `/`）**：
   - **统一 Reload 安全护栏**：修复 `index.html` 与 `providers.html` 中 `#reload-btn` 单击直接请求 `POST /api/reload` 的隐患，全部接入轻量确认对话框（展示当前在途活跃请求数提示，确认后再执行）。
   - **轻量快捷跳转面板（`Cmd+K`）**：零依赖原生 `<dialog>` 实现，输入端口号、Provider 名、Model 名或 `req_...` ID 即可秒级跳转至对应路由池、Provider 详情或请求过滤结果。

#### Step 4.3：手机端（`375px–430px`）与桌面端（`1280px+`）双端响应式硬性规格

| 交互与布局维度 | 桌面端实现规格（`> 860px` / 宽屏 `>= 1280px`） | 手机端实现规格（`<= 768px` 小屏触控） |
| --- | --- | --- |
| **主导航栏（`.sidebar`）** | 左侧 Sticky 垂直侧栏（宽 `232px`，支持一键折叠为 `60px` 纯图标窄栏释放表格宽度），底部包含明暗主题切换与快捷键提示 | **彻底移除顶部横向滚动导航条**，改为**底部固定毛玻璃 5 栏 Tab 导航栏**（`position: fixed; bottom: 0; padding-bottom: env(safe-area-inset-bottom)`，每项高度 `>= 48px`，图标上文字下），首屏垂直空间立省 80px+ |
| **页面顶栏（`.page-header`）** | 保持紧凑 Sticky 顶栏，标题、副标题与操作按钮单行两端对齐 | 紧凑吸顶单行标题 + 右侧精简主操作图标按钮（隐藏冗长英文副标题 `.sub`，次要操作收入菜单），确保首屏直接露出核心指标与前 3 条记录 |
| **筛选器轨道（`.filter-rail`）** | `requests.html` 左侧 `240px` Sticky 常驻筛选栏，右侧流式工作区；`>= 1440px` 支持右侧常驻详情分栏（Master-Detail） | 折叠为工具栏上的 **「Filters (已选 N 项)」触发按钮**，点击弹出底部半屏筛选抽屉，彻底改变原先筛选栏把数据表挤到第二屏的问题 |
| **宽数据表（Requests / Cooldown / Providers / Ports）** | 保留高信息密度对齐表格，`tabular-nums` 等宽数字右对齐，支持列宽拖拽与行悬停高亮 | **CSS/JS 响应式自动切换为结构化卡片列表（Card Stack）**，严禁 7~10 列宽表硬塞横向滚动条：每张卡片首行左为 `Status 徽章 + Provider·Model`，右为耗时；次行为 `Port · Mode(Direct/Relay) · Tokens`；末行为错误摘要或快捷复制，点击整卡弹出详情 |
| **详情抽屉与弹窗（`.drawer` / `.modal`）** | 右侧滑出抽屉（`width: min(600px, 46vw)`）或居中宽弹窗 | **统一转化为底部上滑抽屉（Bottom Sheet）**：`top: auto; bottom: 0; left: 0; right: 0; width: 100%; max-height: 88dvh; border-radius: 16px 16px 0 0`，顶部配拖拽视觉横条与 `44x44px` 关闭热区，适配单手操作 |
| **触控热区与排版下限** | 按钮 `min-height: 34px`，表格正文字号 `13px`，辅助标签 `>= 11.5px` | 所有可点击按钮、分页器、冷却释放按钮、Tab 切换在 `@media (pointer: coarse), (max-width: 768px)` 下强制 **`min-height: 44px; min-width: 44px`**；输入框字号 `16px`（防止 iOS Safari 聚焦时自动放大页面视口！） |
| **视觉与主题系统** | 默认深邃板岩暗色（优化现有 Ambient 光影体系），右上角/侧栏支持一键切换高对比度清爽亮色主题（`[data-theme="light"]`），满足户外手机查看与白天办公场景 | 同套 CSS Token 自动适配系统 `prefers-color-scheme` 与手动锁定，对比度严格保持 WCAG AA/AAA（正文 `>= 7:1`，次要文本 `>= 4.7:1`） |

#### Step 4.4：冒烟测试同步增强（`v3/admin-webui/tests/`）
- 确保原有全部 10 个 `*-smoke.mjs` 用例在新模块化结构下 100% 通过（保留或兼容关键 `id` / `data-*` 选择器，如 `#summary-cards`、`#ports-panel`、`#usage-nav-*`、`#cooldown-panel`、`#route-tree`、`#providers-panel` 等）。
- 新增响应式与防误触冒烟断言：校验 `390x844`（iPhone 视口）与 `1440x900`（桌面视口）下无文档级横向溢出（`document.documentElement.scrollWidth <= window.innerWidth`）、底部导航可见、Reload 二次确认弹窗正常工作、主题切换生效。

**WS-4 验收门禁**：
```bash
npm run verify:webui-smoke
cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-server --test admin_webui_managed
cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-admin
npm run verify:v3-architecture-ci
npm run verify:repo-sanity
```

---

## 3. 全局总验收标准（Definition of Done）

所有阶段合入前，必须按顺序满足以下终态条件：

1. **静态与仓库治理全绿**：
   - `npm run verify:repo-sanity` 通过（无违禁路径、无未忽略脏文件、`package-lock.json` 对齐）。
   - `npm run verify:v3-module-boundaries` 与 `npm run verify:v3-architecture-ci` 全绿，所有架构 YAML 与派生 Wiki 页面（`docs/architecture/wiki/`）完全同步。
   - `npm run verify:v3-cargo-fmt` 与 `npm run verify:v3-clippy` 零警告通过，且 `v3/Cargo.toml` 不再依赖全局 `dead_code = "allow"` 掩盖废弃代码。
2. **代码精简与模块化量化达标**：
   - `routecodex-v3-server` 不再承载 130 KB 的可观测性查询聚合巨石（已迁入 `routecodex-v3-admin/src/observability/`）。
   - `hub_v1/` 按 `skeleton / codecs / operators / sse_trees / assets` 清晰分层，单文件规模收敛，健康/冷却/队列转移收敛为纯算子 + 编译态配置表。
   - 根目录清除失效的 V2 `tsconfig.json`、`eslint.config.js` 与无消费者 Node 依赖，安装脚本默认配置路径统一为 `~/.rcc/config.toml`。
3. **WebUI 双端体验与回归全绿**：
   - `v3/admin-webui/app/views/usage.js`（原 105 KB）与 `providers.js`（原 58 KB）完成模块化拆分，HTML 页面零大段内联 `<style>`。
   - `npm run verify:webui-smoke` 及 `admin_webui_managed` 测试全绿；`390px` 手机视口与 `1440px` 桌面视口均无横向溢出，支持暗/亮双主题、底部触控导航、卡片自适应降级、Reload 二次确认护栏、冷却/权重首页直看与请求重选瀑布流排障。
4. **运行态安全验证（若触发运行态变更）**：
   - 构建并安装候选二进制后，仅在说明中断窗口的前提下执行一次 `rccv3 config check -c ~/.rcc/config.toml` 与 `rccv3 restart -c ~/.rcc/config.toml`，验证 `/health`、真实入口回放与 `~/.rcc/codex-samples` 样本审计零新增本地回归。
