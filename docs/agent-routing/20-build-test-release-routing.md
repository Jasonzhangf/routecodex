# 构建、测试与发布路由

适用于 RouteCodex V4 本地构建、回归、安装与发布。先沿 `v4/AGENTS.md` 与 `docs/agent-routing/15-transparent-proxy-contract.md` 定位受影响 owner 和必要验证；已有效的定位与结果直接复用。

## 开发与测试

当前构建与测试入口位于 `v4/` Rust workspace（`v4/Cargo.toml`），共享表引擎位于 `crates/appsdk-table-engine`：

```bash
cargo build --manifest-path v4/Cargo.toml --workspace
cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins
cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4
appsdk verify .
appsdk verify v4
python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py check-standard --root v4 --strict
python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py audit --root v4 --live --check-code --strict
~/.local/bin/chip-netlist build --root v4 --strict --require-registry --enforce-reuse --enforce-zero-branch
bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all
```

等价 npm 快捷脚本见根目录 `package.json`（`build:v4`、`test:v4`、`verify:v4-ast-gate`、`verify:empirical`、`verify:local`、`pack:v4:release`）。

运行时修复须有真实公开入口或实际 consumer 的成功、失败及副作用断言；存在真实失败样本时，复测同入口样本并保留对照。工具和 gate 变更验证对应 CLI/hook 行为；纯文档改动只检查受影响内容和引用。

## 安装与运行边界

- 正式命令：`rccv4`（`rcc` 与 `routecodex` 为指向 `rccv4` 的兼容软链）。
- 默认配置文件：`~/.rcc/config.toml`；校验与状态查询使用 `rccv4 config check -c ~/.rcc/config.toml` 与 `rccv4 status -c ~/.rcc/config.toml`。
- 本机构建打包：`bash scripts/v4/pack-release.sh`（产出 `v4/artifacts/release/routecodex-v4-<version>-<os>-<arch>.tar.gz` 与 `.sha256`）。安装时先复制为 `~/.local/bin/rccv4.new` 并赋权，再原子 `mv` 覆盖 `~/.local/bin/rccv4`。
- 安装与运行结果必须分别报告，不能从构建通过推断线上已生效。
- 实时流量端口（如 `4444` / `7777` / `10000`）重载时只允许执行一次正式 `rccv4 restart`（或兼容入口 `rcc restart`），并提前说明预计中断。禁止用 `stop` + `start` 代替 `restart`；`stop`/`start` 仍须提前说明中断并获得批准。失败后先查明原因，不盲目重复重启。

## 对外发布渠道

1. GitHub Releases（主渠道）：
   - 工作流：[`.github/workflows/release.yml`](../../.github/workflows/release.yml)（`workflow_dispatch` 手动触发，支持 `tag` 入参，默认 `v<v4-runtime version>`）。
   - 版本真源：`v4/skeleton/v4-runtime/Cargo.toml` 的 `[package].version`（`pack-release.sh` 与 `release.yml` 共同读取此字段；同步更新各成员 `Cargo.toml`、`crates/appsdk-table-engine/Cargo.toml`、`package.json` 与 `package-lock.json`）。
   - 双平台矩阵：`ubuntu-latest`（`linux-x86_64`）与 `macos-latest`（`darwin-arm64`）分别跑完 `repo-sanity`、`cargo test`、`v4-ast-gate`、`verify-v4.sh all` 与 `pack-release.sh`，最后由 `publish` job 校验 tag/Release 不重复并上传 `.tar.gz` 与 `.sha256`。
   - 触发命令：`gh workflow run release.yml --repo Jasonzhangf/routecodex --ref main -f tag=v0.91.0`。
2. Rust Git 渠道（立即可用）：
   - 用户可直接通过 `cargo install --git https://github.com/Jasonzhangf/routecodex.git --tag v<version> v4-runtime` 安装 `rccv4`。
3. `crates.io` 渠道（待启用）：
   - `v4/Cargo.toml` 当前通过 Git 依赖引用 `Jasonzhangf/appsdk` 的 `appsdk-chip-compiler` 与 `pipeline_runtime`。待上游 `appsdk` crate 完成 `crates.io` 发布后，再切换为版本号依赖并启用 `crates.io` 发布流程。

历史 `scripts/install-release.sh` 与 `scripts/deploy/*` 为旧版 V3 部署残留，不作为 V4 正式发布入口。

## 表驱动引擎真源

- 仓库共享表引擎 crate 位于 [`crates/appsdk-table-engine`](../../crates/appsdk-table-engine/README.md)，通过 `v4/Cargo.toml` 的 `[patch."https://github.com/Jasonzhangf/routecodex.git"]` 指向本地路径。
- 规则表声明条件、动作与预期；唯一引擎决定适用行、执行计划与拒绝结果。新增校验或策略优先写入表和受管芯片电路，不在 shell 层手写分支匹配器。
