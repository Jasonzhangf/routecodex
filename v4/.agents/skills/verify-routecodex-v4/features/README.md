# RouteCodex V4 Verification Map

M0 覆盖 `rccv4` 公开 CLI 入口的配置发布电路与 10 本体表巡检。所有测试运行在隔离 `HOME` 与临时目录中，不读写 `~/.rcc/config.toml`。

## Features

- [config-validation.md](./config-validation.md)：合法多协议静态配置通过、未知协议拒绝、缺 default/空 tier 拒绝、`oauth` 刷新拒绝、`ontology inspect` 返回 10 对象与独立状态表清单。
