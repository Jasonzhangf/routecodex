# RouteCodex verification map

本目录是 `verify-routecodex` 的 Feature 地图。先读本页，再按任务读取对应 Feature 配方。

## Baseline preconditions

- 从仓库根目录运行 `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh launch`，只驱动本次启动的隔离实例。
- 使用隔离 `HOME`、隔离状态目录、动态 loopback 端口和受控 OpenAI Chat 上游；不得读写生产 `~/.rcc/config.toml` 或 4444/7777。
- `scripts/verify-routecodex.sh doctor` 必须通过后才能开始 Drive。
- 每次 Drive 失败后重新运行 Doctor；不得带病继续或改用生产实例。
- 证据写入 `.appsdk-control/verification/routecodex/evidence/<run-id>/`，不得放入会被 Cleanup 删除的 `runs/` 目录。

## Driving conventions

- 每个 Feature 从 Launch 后的基线状态开始；需要重置时先 Cleanup，再 Launch 新 run。
- 每条命令都是字面命令，不替换其中的端口、run id 或字段名。
- 只通过公开 CLI、HTTP listener 和受控上游边界驱动，不调用内部 setter 或测试后门。
- 同时保存命令退出码、HTTP 状态、响应体和可观察副作用（例如上游实际收到的请求日志）。
- `cleanup` 后必须确认证据目录和关键文件仍存在；端口关闭和证据存活分别报告。

## Proof and skip reporting

- 记录 Feature ID、入口点、命令、退出码、stdout/stderr、HTTP 状态和响应体。
- 失败或无法触达的路径标记为 `verified-unreachable`，写清尝试过的入口和缺失前置条件，不得用其他入口的成功替代。
- 不得把 `launch` 或 `/health` 单独当作 Chat 转发已修复的证明。

## Features

- [Config validation](./config-validation.md)：隔离 `rccv3 init`、合法配置校验和非法配置拒绝。
- [Server health](./server-health.md)：隔离 server 启动、health 身份匹配和 status 查询。
- [Chat forwarding](./chat-forwarding.md)：公开 `/v1/chat/completions` 入口经受控上游返回模型内容，并核对客户端响应和上游副作用。