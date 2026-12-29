---
name: verify-routecodex
description: "RouteCodex 隔离实证验证：启动独立多协议配置与双候选受控上游，通过公开 CLI 与 HTTP/SSE 入口驱动配置校验、服务健康、4 协议转发、Provider 错误切换与空响应 502 恢复、工具标记收割及托管热重启，保留清理后仍存活的行为证据。"
---

# RouteCodex 隔离实证验证

本 Skill 是 AppSDK 要求的项目级唯一公开入口实证验证环境（`.appsdk/project.json` 的 `blackbox_test_command` 与 `verification_skill`）。它只驱动本次启动的隔离实例，不连接或修改生产 `~/.rcc/config.toml`、`4444`/`7777`/`8777` listener 或其他用户的进程。

## 工作区与候选验证

工作区成员移除后，在仓库根目录执行以下检查；`v3/node_modules` 须已具备 `v3/package-lock.json` 对应的本地依赖：

```bash
(cd v3 && node scripts/verify-isolation.mjs)
(cd v3 && cargo metadata --locked --no-deps --format-version 1)
```

隔离检查须通过。核对 metadata 的 `workspace_members` 与 `workspace_default_members` 仍包含共享库 `provider-compat-core`、`appsdk-table-engine`（目录 `crates/routecodex-v3-fsm`）和 CLI 包 `routecodex-v3-cli`，且 CLI 的 `targets` 保留 `rccv3` binary。当前 `v3/Cargo.toml` 未显式设置 `default-members`，以 metadata 的实际结果为准。

对已构建的候选，直接指定原路径执行既有隔离闭环，不复制、不安装、不签名：

```bash
VERIFY_RCCV3_BIN="$PWD/v3/target/debug/rccv3" \
  .agents/skills/verify-routecodex/scripts/verify-routecodex.sh all
```

release 候选改用 `$PWD/v3/target/release/rccv3`；从 `launch/binary-identity.txt` 和 `run.json` 核对本次实际使用的路径与版本。

## Launch

在仓库根目录运行：

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh launch
```

行为：

- 确定性解析候选 `rccv3` 二进制：优先 `VERIFY_RCCV3_BIN` → `v3/dist/bin/rccv3`（`install-cli.mjs` 落盘候选产物）→ `v3/target/release/rccv3` → `v3/target/debug/rccv3` → `PATH` 中 `rccv3`，并将二进制路径与 `--version` 写入 `run.json` 和 `launch/binary-identity.txt`。
- 分配三个互不冲突的空闲 loopback 端口：公开业务端口 `PORT`、隔离管理端口 `ADMIN_PORT`（通过 `ROUTECODEX_V3_ADMIN_BIND` 注入，避免与生产 `8777` 冲突）和受控上游端口 `MOCK_PORT`。
- 在隔离 `HOME` 中验证真实 `rccv3 init` 与 `rccv3 config check`，并写入开启 4 协议（`openai_chat`、`responses`、`anthropic`、`gemini`）及两级候选池（`p1/m1` → `p2/m1`）的 V3 配置，启动 `rccv3 server start --config <isolated-config>`。
- 将运行元数据写入 `.appsdk-control/verification/routecodex/runs/<run-id>/run.json`，启动证据写入 `.appsdk-control/verification/routecodex/evidence/<run-id>/launch/`。

## Doctor

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh doctor
```

只读核对候选二进制、隔离配置、受控上游 PID、证据目录可写性、`rccv3 config check` 以及 `/health` 返回的 `status = "ok"`、`port` 和 `server_id = "verify_isolated"`。Doctor 失败时不得继续 Drive。

## Drive

功能配方在 [features/README.md](features/README.md)，稳定命令如下：

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive config-validation
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive server-health
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive chat-forwarding
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive protocol-matrix
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive error-failover
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive tool-harvest
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive managed-restart
```

`drive all` 依次完整执行以上 7 个核心公开入口实证 Feature。

## Evidence

- 证据根（清理后必须存活）：`.appsdk-control/verification/routecodex/evidence/<run-id>/`
- 运行 scratch（Cleanup 删除）：`.appsdk-control/verification/routecodex/runs/<run-id>/`
- 每个 Feature 持久化命令退出码、HTTP 状态、JSON/SSE 响应体、断言摘要及受控上游真实捕获的 `mock-requests.jsonl`。

## Cleanup

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh cleanup
```

Cleanup 只操作本次 `run.json` 记录的隔离配置、精确 `SERVER_PID` 与 `MOCK_PID`，断言 `PORT`、`ADMIN_PORT`、`MOCK_PORT` 全部关闭后删除 `runs/<run-id>/`，并确认 `evidence/<run-id>/` 与 `cleanup/run.json` 完整存活。禁止使用 `pkill` 或 `killall`。

## Helpers

唯一可执行辅助入口：`.agents/skills/verify-routecodex/scripts/verify-routecodex.sh`（支持 `launch`、`doctor`、`drive <feature|all>`、`cleanup`、`all`；亦可通过 `npm run verify:empirical` 一键执行完整闭环）。
