---
name: verify-routecodex-v4
description: "RouteCodex V4 隔离实证验证：以独立 HOME 与临时目录通过 rccv4 公开 CLI 验证配置校验、静态凭证准入（拒绝 oauth 刷新）与 10 本体表巡检，清理 scratch 后保留证据。"
---

# RouteCodex V4 隔离实证验证

一键执行：`bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`

## Launch

创建隔离 `HOME` 与 `v4/build-control/temp/run-<id>`，构建或定位 `rccv4` 候选二进制并写入 `binary-identity.txt`。

## Doctor

只读核验候选二进制可执行、隔离目录不指向生产 `~/.rcc`、`/tmp` 或 `4444`/`7777`，并输出 `doctor.json`。

## Drive

仅通过公开 CLI 驱动（`rccv4 config check -c <file>` 与 `rccv4 ontology inspect`），覆盖合法多协议静态配置、`oauth` 刷新拒绝、未知协议拒绝、缺失 `default` 路由池拒绝与 10 对象清单检查。

## Evidence

所有 stdout/stderr、退出码与 `summary.json` 独立落盘到 `v4/.appsdk-control/verification/routecodex-v4/evidence/<run-id>/`，与 `scratch` 目录物理分离。

## Cleanup

精确删除本次 `scratch` 目录与 `.current-run-id`，并校验 `evidence/<run-id>/summary.json` 在清理后仍存活。

## Feature 地图

- [features/README.md](features/README.md)
- [features/config-validation.md](features/config-validation.md)
