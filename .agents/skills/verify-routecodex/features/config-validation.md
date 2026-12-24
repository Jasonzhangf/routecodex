# Config validation

用户可以通过 `rccv3 init` 创建隔离配置，并用 `rccv3 config check` 验证合法配置和拒绝明显非法的配置。这个 Feature 证明公开 CLI 的配置入口在隔离环境中可执行且能区分有效与无效输入。

## Sub-features

- `config-init` creates a minimal isolated config and provider directory.
- `config-valid` accepts the generated config with exit code 0.
- `config-invalid-reject` rejects an invalid config with non-zero exit code.

## How to get to it (user POV)

- 在终端运行 `rccv3 init --config <path> --provider p1 --port <port>`。
- 在终端运行 `rccv3 config check -c <path>`。

## Driving it with verify-routecodex

Preconditions:

- `scripts/verify-routecodex.sh launch` 已成功并建立隔离 run。
- `scripts/verify-routecodex.sh doctor` 通过。

- **Run valid config check.** Run `.agents/skills/verify-routecodex/scripts/verify-routecodex.sh drive config-validation`. Exit code `0`; evidence `config-validation/valid.exit` contains `0`.
- **Check invalid rejection.** Run the same Drive command. Evidence `config-validation/invalid.exit` contains a non-zero code and `config-validation/result.txt` records `valid_exit=0` plus `invalid_exit=<non-zero>`.
- **Inspect proof.** Evidence under `.appsdk-control/verification/routecodex/evidence/<run-id>/config-validation/` contains command stdout/stderr and exit files for both paths.

## Gotchas

- 不要在用户真实 `~/.rcc/` 下运行 init 或 config check；必须使用本次 run 的隔离 `HOME`。
- 非法配置断言必须验证非零退出码，不能只检查 stderr 文本。
- 该 Feature 证明配置校验入口，不证明真实 Provider 已连通或请求转发成功。