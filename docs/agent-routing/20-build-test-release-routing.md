# 构建、测试与发布路由

适用于 V3 本地构建、回归、安装与发布。先沿 `10-runtime-ssot-routing.md` 定位受影响 owner 和必要验证；已有效的定位与结果直接复用。

## 开发与测试

当前构建入口为 `npm --prefix v3 run build`，实现位于 `v3/scripts/build.mjs`。它运行独立构建边界检查、Rust workspace build 和 CLI 产物复制。不要先构建已退役的 `sharedmodule/llmswitch-core`。

按 `docs/architecture/v3-verification-map.yml` 选择受影响用例。运行时修复须有真实公开入口或实际 consumer 的成功、失败及副作用断言。真实失败样本存在时，复测同入口样本并保留 control。工具和 gate 变更验证对应 CLI/hook 行为；纯文档做针对性检查。

不因每次编辑或记录笔记重复运行全部 gate。完整且重大的 milestone 在作者验收后、提交或集成前做一次整体 review。提交、CI、main 合并、推送和清理沿 `05-foundation-contract.md`。

Server 黑盒测试的线程栈前提：`routecodex-v3-server` 的 blackbox 套件在默认 2 MiB 线程栈下会栈溢出中止（`stack overflow, aborting`，SIGABRT），且中止点在不同运行间漂移，属调试构建下的既有环境事实，不是某个提交的回归。CI 经 `v3/scripts/run-v3-cargo-test.mjs` 注入 `RUST_MIN_STACK`（默认 8 MiB）。直接用 `cargo test` 复现这些套件时须显式抬高，例如 `RUST_MIN_STACK=33554432 cargo test -p routecodex-v3-server --test no_response_adjudication_blackbox refill`；不加该变量得到的失败不能作为功能红证据。

## 安装与运行边界

安装命令及其副作用以实际 `scripts/install-global.sh`、`scripts/install-release.sh` 和 `v3/package.json` 为准。`install:release` 当前包含安装及运行时重启/健康检查，不是普通开发检查。不要为治理、文档或 gate 消融调用安装脚本。

正式命令为 `rccv3`；`rcc` 和 `routecodex` 是兼容入口。当前 authoring 配置入口为 `~/.rcc/config.toml`，运行状态使用 `rccv3 status -c ~/.rcc/config.toml` 查询。安装和运行结果分别报告，不能从构建通过推断线上已生效。

4444/7777 承载实时流量。正式 `rccv3 restart`（含兼容入口 `rcc restart`）前须说明预计中断，无需另行人类授权。每次加载新构建只执行一次正式 restart；失败后先查原因，不盲目重复。stop/start（含所有参数及兼容入口）仍须先说明中断并取得人类明确批准，不得用它们或自行接管代替 restart。健康检查不能替代受影响请求重放。

## 对外发布

仅在实际准备对外发布时执行发布所需检查。开发期间不建立 SHA/checksum、候选身份、冻结快照或内容等价包装门禁。不提交构建产物；已发布历史记录不因本次消融重写。

## V3 表驱动测试

白盒与黑盒的选用遵循全局 `coding-principals` 工作流第 2 节。所有用例表、CI 选测表和门禁裁决表必须与生产共用跨项目、跨语言的全局唯一 Table Engine。单个场景也要有稳定标识、输入或初态、动作和独立预期。优先在已有表中加行。

接入前追溯权威实现、构建来源和实际绑定。Rust 和 Node 都要使用该实现的正式入口。共享项目内 crate、共用表名或测试全绿均不足以证明接管。缺少绑定时，记录受影响入口、引擎维护方和恢复条件，禁止在项目内补写匹配器或备用实现。

本仓维护 [AppSDK Table Engine v1](../../v3/crates/routecodex-v3-fsm/README.md)。CI 的唯一依赖入口是 [v3/ci/Cargo.toml](../../v3/ci/Cargo.toml) 的 `table_engine`，它是 `appsdk-table-engine` 的依赖别名。Rust 直接调用该依赖。Node 测试将完整用例标识和可选目标交给同一 Rust 消费者，保留夹具和独立断言。Server 测试沿用 Config 对同一核心的重导出。不得按环境自动切换实现。

验证外部引用时，只将 CI 依赖的 `path` 换成同一实现的 `git` 与固定 `rev`，保留依赖别名，按 Cargo 正常流程刷新 `v3/ci/Cargo.lock`。在两种来源下分别运行 `sh v3/ci/cargo.sh test --locked`、`node --test v3/ci/consumer.test.mjs v3/ci/verdict.test.mjs` 和 `npm run test:v3-hub-skeleton-doc-red-fixtures`。核对相同输入的执行顺序、重复键拒绝、缺失证据与禁止副作用。仓库内开发保留相对路径。

规则表声明条件、动作和预期。引擎决定适用行、执行计划和拒绝结果。测试框架只执行计划，负责真实调用、独立断言、报告与清理。禁止直接遍历原表驱动执行、调用前预选或返回后重新裁决。验收时固定事实，只改一条规则，核对真实入口的执行动作随之变化。再验证引擎拒绝时没有业务副作用，无关场景保持不变。

| 受影响的行为 | 白盒行 | 黑盒行 |
| --- | --- | --- |
| 协议字段映射 | 在 `protocols` 验证映射与边界值。数据仍在 `runtime/tables` | 用安装后的 CLI 和受控上游矩阵核对首个请求、工具历史和客户端结果 |
| 重选、流式交付与取消 | 对新增裁决验证候选、提交状态、下一步、终态与释放条件 | 用 Server 入口分别验证断流后恢复、最后完整 HTTP 错误、最后断流和取消。检查尝试顺序、泄漏、重复交付和断开方式 |
| CI 或门禁 | 验证选测、依赖传播和结果裁决 | 用真实 Git 变更、CLI 和报告正反例核对执行范围、退出码和失败原因。工作流改动还要核对实际 PR 作业 |

确认缺陷后，将触发样本或最小等价输入留在常规入口套件，按同一预期保留修前失败和修后通过的证据。仅接线或行为不变的重构可复用已有行，缺少入口证据时补行。

验收时核对 `scope` 的选择理由、各适用作业和 `summarize` 的结果。已绑定的 Cargo 测试按包及实际通过的测试名核对，安装矩阵按 manifest 的用例 ID 核对。必测项缺失、被忽略、意外跳过或取消都不能算通过。记录外部依赖阻塞和恢复条件，明确区分范围外跳过。
