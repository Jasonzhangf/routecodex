---
name: verify-routecodex
description: "RouteCodex 隔离实证验证：启动独立配置与受控上游，通过公开 CLI 和 HTTP 入口驱动配置校验、服务健康与 Chat 转发，保留清理后仍存活的行为证据。"
---

# RouteCodex 隔离实证验证

本 Skill 是 AppSDK 要求的项目级实证验证环境。它只驱动本次启动的隔离实例，不连接或修改生产 `~/.rcc/config.toml`、4444/7777 listener 或其他用户的 RouteCodex 进程。

## Launch

在仓库根目录运行：

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh launch
```

行为：

- 在隔离 `HOME` 和状态目录中调用真实 `rccv3 init` 生成配置。
- 选择两个当前空闲的 loopback 端口：一个给 RouteCodex 公开入口，一个给受控 OpenAI Chat 上游。
- 用测试端口启动 `rccv3 server start --config <isolated-config>`。
- 将运行元数据写入 `.appsdk-control/verification/routecodex/runs/<run-id>/run.json`，并更新 `runs/latest`。
- 将启动日志写入 `.appsdk-control/verification/routecodex/evidence/<run-id>/launch/`。

Ready 条件是 `GET http://127.0.0.1:<server-port>/health` 返回 HTTP 200 且 JSON `status = "ok"`、`port` 与启动端口一致。若 10 秒内未 ready，脚本会停止本次启动的隔离 server 并终止本次 mock 上游。

需要指定二进制时设置 `VERIFY_RCCV3_BIN`；默认按 `v3/target/release/rccv3`、`v3/target/debug/rccv3`、`PATH` 中 `rccv3` 的顺序查找。`VERIFY_RUN_ID` 可复用已有隔离 run；`APPSDK_VERIFY_CONTROL_ROOT` 可改证据和运行目录根。

## Doctor

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh doctor
```

Doctor 只读检查：

- `rccv3` 二进制可执行，隔离配置存在。
- 受控 mock 上游进程存活，证据目录可写。
- `rccv3 config check -c <isolated-config>` 通过。
- `/health` 可达且返回的 `status`、`port` 与本次 run 匹配。

Doctor 失败时不得继续 Drive；先 `cleanup` 当前 run，再重新 `launch`。

## Drive

功能配方在 [features/README.md](features/README.md)，本入口只列稳定命令：

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive config-validation
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive server-health
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive chat-forwarding
```

`drive all` 依次执行三个 Feature。驱动前必须 Doctor 通过；驱动失败后必须重新 Doctor，禁止带病继续。

## Evidence

- 证据根（清理后必须存活）：`.appsdk-control/verification/routecodex/evidence/<run-id>/`
- 运行 scratch（Cleanup 删除）：`.appsdk-control/verification/routecodex/runs/<run-id>/`
- 每个 Feature 保存命令 stdout/stderr、退出码、HTTP 状态、响应体和结果断言摘要。
- `chat-forwarding` 同时保存受控上游实际收到的请求日志 `mock-requests.jsonl`，证明请求经过公开入口到达外部 Provider 边界并返回客户端响应。
- `cleanup` 保存隔离进程停止记录、端口关闭检查、`run.json` 副本，并断言证据目录与文件仍然存在。

## Cleanup

```bash
.agents/skills/verify-routecodex/scripts/verify-routecodex.sh cleanup
```

Cleanup 只操作本次 `run.json` 记录的隔离配置、状态目录和精确 PID：

1. 用隔离 `HOME` 和状态目录执行 `rccv3 server stop --config <isolated-config>`。
2. 若隔离 listener 端口仍由记录的 `SERVER_PID` 占用，向该精确 PID 发送终止信号。
3. 向记录的 `MOCK_PID` 发送终止信号。
4. 断言两个端口关闭、mock PID 不存在。
5. 删除 `.appsdk-control/verification/routecodex/runs/<run-id>/`，但不删除证据目录。
6. 断言证据目录与 `cleanup/run.json` 仍然存在。

禁止使用 `pkill`、`killall` 或按进程名批量终止。

## Helpers

唯一辅助脚本：可执行的 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh`。

- `launch`：创建隔离实例并写 `runs/latest`。
- `doctor`：只读健康检查。
- `drive <feature|all>`：按 [features/README.md](features/README.md) 驱动公开入口并写证据。
- `cleanup`：按记录 PID 清理并确认证据存活。
- `all`：完整执行 Launch → Doctor → Drive all → Cleanup 自证闭环。

脚本输出和退出码是判定依据；不要只根据 `cleanup` 输出或端口未报错推断 Drive 成功。