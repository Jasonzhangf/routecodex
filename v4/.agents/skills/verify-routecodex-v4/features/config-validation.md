# Config validation

用户可以通过 `rccv4 config check -c <path>` 验证合法多协议静态配置并拒绝非法或 `oauth` 刷新配置，同时通过 `rccv4 ontology inspect` 检查 10 个受管 Object 与芯片注册表。

## Sub-features

- `config-valid` accepts valid 4-protocol static-auth TOML with exit code 0 and JSON `status: ok`.
- `config-oauth-rejected` rejects `type = "oauth"` with non-zero exit code and explicit oauth error.
- `config-bad-protocol` rejects unknown entry protocol identifiers with non-zero exit code.
- `config-missing-default` rejects servers missing the `default` route pool with non-zero exit code.
- `ontology-inspect` returns exit code 0 with all 10 managed objects and registered chips.

## How to get to it (user POV)

- 在终端运行 `rccv4 config check -c <config.toml>`。
- 在终端运行 `rccv4 ontology inspect`。

## Driving it with verify-routecodex-v4

Preconditions:

- `verify-v4.sh launch` 已建立隔离 `HOME` 与 `scratch` 目录并记录二进制身份。
- `verify-v4.sh doctor` 通过且确认隔离目录不指向生产 `~/.rcc`。

- **Run all M0 checks.** 执行 `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all`。
- **Inspect proof.** 验证 `v4/.appsdk-control/verification/routecodex-v4/evidence/<run-id>/summary.json`、`exit-codes.txt` 与各场景 stdout/stderr 在 `cleanup` 后仍存活。

## Gotchas

- 严禁在真实 `~/.rcc/config.toml` 上跑写入或修改。
- 非法配置断言必须同时检查非零退出码；`oauth` 刷新拒绝必须显式包含 `oauth` 诊断。
- M0 仅覆盖配置发布电路与本体巡检，不证明 HTTP/SSE 转发或托管热重启。
