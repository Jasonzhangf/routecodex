# RouteCodex V3 完成度与算子化审计

审计日期为 2026-12-05（America/Los_Angeles）。生产源码基线为 GitHub `main` 与本地 `origin/main` 核对一致的 `91ee024e62`。按用户此前确定的顺序评估请求、响应和错误主线，同时复核受影响的 CI、旧夹具、PR、运行状态和工作树。依据分为源码调用、图治理、公开入口测试、合入和运行回执。公开测试复用本次核对的 GitHub 作业与已有本地记录，本次另实跑静态门禁、Rust 格式检查、旧 H2 命令和监听健康检查。[架构入口](../../docs/architecture/dagpipe/README.md)

## 结论

V3 已形成共用请求骨架，Relay JSON 和 Direct/Relay 响应提交已有实际图执行。全局算子化仍未完成。最明确的生产接线缺口是 Error，Gemini SSE 还出现两层封帧和两套预算入口。Hosted Search 和 H2 退役的组合候选已经通过上一基线的必需 CI，主线变更后仍待集成。项目整体就绪度按主线、产品变体、CI 与部署分别判定。

| 范围 | 当前完成度 | 剩余验收 |
| --- | --- | --- |
| 请求主干 | 九个业务阶段经生产切片覆盖。Direct、Relay 共享入口与 Provider 出站骨架，Direct 改写经固定 hook 阶段 | Hosted Search 修复合入后复验首次上游请求、配对结果和补跑 |
| Relay JSON 响应 | 四协议生产入口使用响应整图或已归一化后的同图后段。五个业务阶段各有生产位置 | Hosted Search 回射的最新主线回执 |
| Relay SSE / Direct 响应 | 共用 Frame 执行已覆盖完整尝试的提交边界。原生流解码和协议投影仍由各 codec 提供，Direct 保留既有 hook 行为 | Gemini 的逐帧封口、预算和错误归属消融。逐帧接线与完整响应图分别验收 |
| 错误主线 | 共享类型、决策构造器和六节点编译图均存在。生产通过类型化函数手工连接 | 生产终态执行 Err01–Err06。可恢复尝试经真实图执行到 Err05，再启动下一尝试 |
| CI 与测试夹具 | CI 变更范围判断、Git hook 回归和多项公开行为测试已迁 Rust | H2 退役尚未合流。YAML、Node 测试调度和若干 JS 架构反例仍在用 |
| 其他模块 | Provider Interface、Usage、Health 等业务图有静态治理。Admin、配置、生命周期、Debug、OAuth 等各有 Rust crate | 各模块的真实执行与产品验收需沿各自入口判断。Usage 扩容候选仍有失败的远端门禁 |

## 请求与响应生产路径

### 请求

- HTTP、Responses WebSocket 和内部 refill 共用 Capture。Direct 与 Relay 都有生产调用到 `request_ingress.rs`。归一化与 Resolve 通过入口切片，Relay 的计划与治理通过准备切片，Provider 的标准投影、兼容、编码和构造传输请求通过出站切片。实际网络发送和新尝试调度归 Runtime。`run_precompiled_request_graph` 的全部九节点一次执行用在测试，生产按入口、计划、候选和出站的生命周期切片执行。[Direct 入口](../../v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs#L200) · [Relay 入口](../../v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs#L1243) · [切片执行](../../v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs#L730)
- Anthropic 原生 Hosted Search 经 Responses 往返时，须保留 URL-only 结果、调用标识和匹配的工具结果。#719 候选已覆盖公开 HTTP JSON/SSE、续轮首候选和双历史内部补跑，当前远端 `main` 仍缺候选提交。主干接线可以验收，Hosted Search 的交付状态仍为待合入。[PR #719](https://github.com/Jasonzhangf/routecodex/pull/719)

### 响应

- #717 合入四协议 Relay 的 SSE 提交，以及 Direct JSON、SSE 和折叠 JSON 对共享 Frame 的接线。Relay JSON 经过 `run_precompiled_response_graph` 或已归一化后的 `run_precompiled_normalized_response_graph`。这些生产入口可以用代码定位。已移除闲置的 Responses SSE commit 图。[PR #717](https://github.com/Jasonzhangf/routecodex/pull/717) · [Relay 响应骨架](../../v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs#L877)
- #720 将 OpenAI Chat 与 Direct 的 SSE `[DONE]` 收口到同一个字节构造函数。#721 将 Gemini native wire 和跨协议单帧投影接到 `ResponseStage::Frame`。SSE 完整尝试的缓冲、可交付性和最终封口仍由 Runtime 承担，codec 的协议状态机仍参与消费上游流。Direct 与 Relay 的业务改写各走自己的已声明边界。[PR #720](https://github.com/Jasonzhangf/routecodex/pull/720) · [PR #721](https://github.com/Jasonzhangf/routecodex/pull/721)

## 剩余缺口

### 1. Gemini SSE 有两个封口和预算入口

`project_v3_gemini_client_sse_stream` 为单帧建 `V3CommittedClientSseBuilder`，使用 `V3AttemptBudget::process_default()`，把该帧标记为终点后封口。原生 Gemini 流用队列保存这些单帧流，拉取时把 `Bytes` 复制成 `Vec<u8>`。外层 Runtime 仍把投影帧写入真实请求的 `attempt_budget`，观察真实协议终态，再为整次尝试执行共享 Frame。`process_default()` 的源码合同将它限于合成投影和测试。两次 Frame 执行、两层内存预留、一次复制和默认预算进入生产均可从源码确认。[Gemini 逐帧封口](../../v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs#L633) · [Runtime 尝试缓冲](../../v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs#L2543) · [预算合同](../../v3/crates/routecodex-v3-runtime/src/execution_control.rs#L617)

单帧 Frame 和 builder 失败目前经 `String` 回到流消费者。消费者在缺少 typed 治理观察时按上游正文或截断传输分类，这是本地资源失败进入上游分类的源码路径。本次没有重放预算边界或注入失败，实际流量影响、健康状态影响及发生频率仍待公开回归确定。收口验收应锁定一个完整尝试提交 owner，覆盖多帧单 chunk、错误前缀隔离、配置预算和本地封帧错误归属。[流错误分类](../../v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs#L2574) · [既有 Gemini 公开测试](../../v3/crates/routecodex-v3-server/tests/gemini_sse_attempt_public.rs#L566)

### 2. Error 六节点图可编译，生产决策仍走直接构造

当前 `PreparedOperationRunner` 编译错误图并准备单节点切片。生产 Err01 和 Err06 的命名入口直接调用 `build_v3_error_01_*` 和 `build_v3_error_06_*`，再序列化 typed 结果。Err02–Err05 由 `run_v3_error_02_to_05_decision_operators_with_target_recovery` 直接串联四个 builder。Direct 与 Relay 都消费该决策。当前源码未发现这些错误生产调用执行已编译的 Error 图或节点切片。这一判定更新了先前把 Err01、Err06 命名入口记作 SDK 执行的结论。[预编译](../../v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs#L305) · [Err01](../../v3/crates/routecodex-v3-runtime/src/operation_runner/operators/err01_source_raised.rs#L17) · [Err02–05](../../v3/crates/routecodex-v3-runtime/src/operation_runner/error_decision.rs#L34) · [Err06](../../v3/crates/routecodex-v3-runtime/src/operation_runner/operators/err06_client_projected.rs#L7)

调用账本的错误段落仍写运行时执行 Err01、Err02–05、Err06 三个已编译切片。实际调用与该声明存在差异。静态图治理实跑通过，Operation Runner 门禁显示两个必需图及一个 deferred 图。Operation Runner 门禁会检查部分请求 Rust 调用锚点，Error 部分主要校验声明、节点、连边和资源。错误阶段需要一个可在公开入口证实的执行断言，能检出退回 builder 直调。[Call map](../../docs/architecture/v3-mainline-call-map.yml#L10072) · [Error 门禁](../../v3/scripts/architecture/verify-v3-operation-runner-dagpipe.mjs#L1528)

终态合同还有文档口径冲突。需求 v9 和已合入的 `ProjectExternalHttp` 路径允许在确已耗尽且持有最后一次合格真实 HTTP witness 时投影。`AGENTS.md` 的部分旧段落仍写耗尽一律断流。当前已有 Responses SSE 的真实最终 HTTP 错误回归。错误链接线应以有效需求和该类公开回归锁定边界，另验证内部 599、上游实际状态、无 witness 失败与取消。恢复分支在 Err05 把 typed 决策交回 Runtime，以新尝试继续。[有效需求记录](../../.appsdk/requirements.json) · [当前合同](../../AGENTS.md#L11) · [已有公开回归](../../v3/crates/routecodex-v3-server/tests/fa22072_error_decoupling.rs#L936)

### 3. 旧校验退役与 CI 覆盖还有实际缺口

- `scope` 作业已运行 `v3/ci` Rust 判定与行为测试。Exec-command、部分旧 V2 门禁及运行时测试已迁现行入口。`run-v3-cargo-test.mjs`、安装矩阵和架构反例仍有 Node 调度。保留当前真实行为覆盖，并按每条旧夹具的独立失败模式决定退役范围。[CI workflow](../../.github/workflows/test.yml#L35) · [Rust scope](../../v3/ci/src/scope.rs#L127)
- 主线 `npm run verify:v3-h2-equivalence-harness` 实跑退出 1，报 `MODULE_NOT_FOUND`。根别名指向缺失的 `scripts/architecture` 文件，实际旧脚本仍在 `v3/scripts`。现行 Rust H2 CLI 公开回放已存在，#718 的退役提交已包含在 #719。[根脚本](../../package.json#L156) · [Rust 回放](../../v3/crates/routecodex-v3-cli/tests/h2_p6_controlled_replay.rs) · [PR #718](https://github.com/Jasonzhangf/routecodex/pull/718)
- #721 的 PR 必需 `test` 成功，release 构建、安装后矩阵和 scoped/host 测试均成功。其 canonical verification stack 被 scope 跳过。当前 `cargo fmt --manifest-path v3/Cargo.toml -p routecodex-v3-runtime -- --check` 实跑退出 1，差异集中在 #721 的 Gemini 文件。主线 #721 push 的 `test` 被取消，后续 #722 仅改文档的 push 跳过 `test`。所缺证据是主线产品改动对应的全量门禁回执，以及受影响 Rust 代码在 scoped 作业里的格式检查。[#721 PR CI](https://github.com/Jasonzhangf/routecodex/actions/runs/47487121998) · [#721 主线 CI](https://github.com/Jasonzhangf/routecodex/actions/runs/47495430503) · [#722 主线 CI](https://github.com/Jasonzhangf/routecodex/actions/runs/47498506503)

## 交付和运行账本

| 项目 | 核对结果 |
| --- | --- |
| 远端 `main` | `91ee024e62`。#717、#720、#721 已合入。最新 #722 的差异只有 `AGENTS.md` |
| 本地 `main` | 审计结束时已同步到 `91ee024e62`，相对 `origin/main` 为 0 ahead、0 behind。刚开始观察到的 `AGENTS.md` 差异已随主线更新消失。现有审计稿和其他未跟踪产物仍在 |
| Hosted Search 与 H2 | #719 的组合候选旧基线 `scope`、`repo-sanity`、`v3-fast-gates` 和必需 `test` 全部通过。#718、#719 当前均 `OPEN`、`BEHIND`。`main` 启用严格 `test` 检查 |
| Provider Usage | 640 MiB 扩容候选 #705 尚开放，`v3-fast-gates` 失败，`test` 跳过。该事项独立于代理算子接线 |
| 共享运行实例 | `rcc status` 为 `running`，4444、7777、10000 的 `/health` 返回 `ok`，build version 为 `0.90.4953`。本次证据覆盖可用性，#720/#721 对应运行版本及业务回放仍需独立回执 |
| 其他模块图 | DAGPipe 治理检查登记的 11 张静态图均通过。Provider Interface 与 Usage、Health 等扩展登记属于拓扑覆盖，其生产执行以各模块实际消费者为准 |

[组合 CI](https://github.com/Jasonzhangf/routecodex/actions/runs/47350530951) · [Provider Usage PR #705](https://github.com/Jasonzhangf/routecodex/pull/705) · [图登记](../../docs/architecture/dagpipe/modules.json)

## 收口顺序和完成条件

1. Hosted Search / H2 现有交付负责人将组合候选与最新 `origin/main` 合流，复验变化所影响的 Rust 公开入口。待当前提交的必需 CI 和独立复核齐备，沿现有 PR 合入。用首候选接受请求和续轮结果配对证明 Hosted Search，用根 H2 的 Rust CLI 回放和失效别名删除证明退役。
2. 响应链负责人核实 Gemini 预算和 typed 错误的公开反例，收敛到一次尝试提交，补格式和受影响 CI 检查。以 native 和跨协议 Gemini SSE 回放、紧预算、失败前缀隔离及原始上游状态保留验收。
3. 请求、响应验收后，Error owner 把生产源与共享六节点图接通，消融手工串联，更新调用账本和回归门禁。可恢复路径通过 Err05 发起新尝试，终态路径到 Err06。HTTP、SSE、WebSocket 公开入口覆盖最终 witness、内部错误和取消。
4. 主线交付负责人在后续 PR 合入后维持本地 `main` 与 `origin/main` 同步，分别留存实际合入版的 build、安装、正式 restart、健康、同入口回放和样本回执。CI 负责人用前述已复现的 H2 和 Rust 格式缺口检验 scoped gate。

本次写入这份报告。产品代码、测试和 Git 分支保持现场状态。静态脚本和本地健康查询自然退出，审计没有拉起临时服务、开启测试窗口或重启共享实例。
