# RouteCodex V4 Contract

本文件仅约束 `v4/` 子树；完整架构见 [v4-architecture-and-ontology-blueprint.md](docs/architecture/v4-architecture-and-ontology-blueprint.md)。

## 硬红线（零豁免）

1. 独立边界：不得修改 `v3/` 或根 `.appsdk/project.json`；不得调用 `rcc restart` 操作线上 4444/7777；二进制命名为 `rccv4`。
2. 反膨胀零债（`zero_debt: true`）：分层单文件行数上限零豁免（`circuit_pure <= 450`、`table <= 550`、`shell <= 400`、`test_or_script <= 600`），受 `.appsdk/project.json` `bloat_budget` 约束。
3. 严格共享算子（禁止近似重写）：
   - 写新逻辑前先查 `appsdk dagpipe operators --query <kw>` 与 `appsdk catalog search <kw>`。
   - 直接复用 `pipeline_runtime::operators`、`pipeline_runtime::sealed` 与 `appsdk-table-engine`；禁止自造 `find_rule`、`eval_pla`、`transition_reduce`、`lookup_unique`、`retry_backoff` 等局部等价实现。
   - 跨 >= 2 个模块或电路复用的纯逻辑必须沉降 `v4/operators/v4-ontology` 并注册 `L0`（`fan-in >= 2`）。
   - 不建 `.appsdk/reuse-baseline.json`，禁用 `@reuse:waiver`。
4. 执行 DAG 与对象状态分离：
   - 执行链严格 SESE 无环 DAG（`#[appsdk_chip_compiler::compile_chips(typed)]` + `StaticChain::bind_chips`），禁止手写 `.graph.json` 双轨。
   - 全部 10 个 Object 状态机允许有环，各持唯一独立 `@table:transitions`（复用 `fsm::TransitionRow` / `fsm::transition_reduce`）。
5. 零手写控制流与三锁 Shell 白名单：
   - `config/`、`operators/`、`skeleton/` 下所有非 shell `.rs` 文件必须标注 `// @chip:circuit-pure`，且在 `#[cfg(test)]` 外禁止 `if`、`match`、`for`、`while`、`loop`、`.iter().find|any|position`。
   - 最外层薄 IO / CLI / serde ACL 文件必须逐一登记在 `.appsdk/shell-manifest.json`（含 `max_loc <= 400`、`allowed_effects`、`reason`），Shell 函数 `<= 50` 行且 `<= 6` 分支，并与 `.nncode/checks.toml` `allowed_scopes` 交叉校验。
6. 编译期 Ontology 封闭：
   - 10 大受管 Object 状态容器与线性 `DispatchAuth`（基于 `pipeline_runtime::sealed::CapabilityToken`）必须字段私有、无 `Deserialize`、无 `Default`、仅 owner 可签发/构造。
   - 禁止新增 `ports` / `adapters` / `composition` / `facade` / `dto` 目录。

## 必过门禁

```bash
cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins --tests
appsdk verify v4
~/.local/bin/chip-netlist build --root v4 --strict --require-registry --enforce-reuse --enforce-zero-branch --enforce-shell-complexity --enforce-sealed-ontology --enforce-banned-reimpl
python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py check-standard --root v4 --strict
python3 ~/.agents/skills/table-driven-architecture/scripts/table_tool.py audit --root v4 --live --check-code --strict
nn-code check --repo . --scope v4 --config v4/.nncode/checks.toml --all-files --compact
nn-code unused --repo . --scope v4 --symbol <sym> --ignore-tests --compact
bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all
```
