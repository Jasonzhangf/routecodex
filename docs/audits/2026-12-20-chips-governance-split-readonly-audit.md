# v3 芯片/治理/拆分 只读审计（2026-12-20）

> 只读审计。未改任何 `.rs`，未执行 git 写操作。
> 基线：main `b1e69129c`（干净）；对照工作树 `feat/wave7b-sse-protocol-tables-20261217-20261217` @ `aa28bd340`。
> 所有结论均有实测命令支撑，见各节「证据」。

---

## 结论速览

| # | 问题 | 判定 | 一句话 |
|---|---|---|---|
| 1 | 共用芯片路径是否走通 | **部分走通（探针级）** | 芯片能加载、能跑、conformance PASS，但生产**数据面零调用**；唯一活路径是写死 fixture 的 inspect 探针 |
| 2 | 治理是否已通 | **不通** | `chip-netlist --strict --require-registry` EXIT=2；`@table:chips` 全仓 0 命中；治理工具**未接入 CI** |
| 3 | 大芯片能否拆小芯片并共用 | **完全未开始** | 50 颗芯片 fan-in 全为 1，`reused_chip_ids=0`；无共享芯片库 crate |

---

## 1. 共用芯片路径：走通了吗

### 1.1 已走通的部分（能力面）

| 项 | 状态 | 证据 |
|---|---|---|
| 芯片产物加载 | ✅ 通 | `sealed_wasm_host.rs` 的 `resolve_sealed_wasm_root` + `APPSDK_SEALED_CHIPS_DIR` 覆盖 |
| 芯片求值 | ✅ 通 | `eval_with_cold<F>`（`sealed_wasm_host.rs:886`） |
| 芯片侧一致性 | ✅ 通 | `wasm-chip-conformance.mjs` 对 sse-decode 0.1.0/0.2.0/0.3.0 **PASS ×3** |
| inspect 面可见 | ✅ 通 | `v3_dagpipe_inspect_report()` → `native_chip_chains`（`error_decision.rs:152-180`），含 18 条 chain descriptor |
| 版本常量绑定 | ✅ 通 | `sealed_refs=2` 精确对应 `sealed_harvest.rs:22`、`:24` |

### 1.2 未走通的部分（数据面）

**GAP-1：sealed 芯片在生产数据面零调用。**

```
$ grep -rn "run_v3_protocol_wire_encode_sealed\|run_v3_protocol_harvest_and_seal\|verify_v3_sealed_protocol_circuits_live" --include=*.rs v3 | grep -v sealed_harvest.rs
（空输出）
```

生产可达的唯一路径是 `error_decision.rs:156` 调 `v3_dagpipe_inspect_report()` → `verify_v3_sealed_protocol_circuits_live()` → `execute_v3_sealed_protocol_circuits_witness()`，输入是写死 fixture（`raw_sse` 常量、`model:"gpt-5"`、`content:"ping"`），**不承载任何真实请求数据**。

`build_provider_wire_payload` 全仓仅 2 行（定义 `provider_req_outbound_08_wire_payload.rs:115` + 调用 `:71`），当前**未接芯片**。

**GAP-2：阶段 A（镜像对齐）尚未落地，main 与 wave7b 都没有。**

```
$ grep -n "SEALED_WIRE_ENCODE_CHIP_VERSION: &str" v3/crates/routecodex-v3-protocols/src/sealed_harvest.rs
main:   24:pub const SEALED_WIRE_ENCODE_CHIP_VERSION: &str = "0.1.0";
wave7b: 24:pub const SEALED_WIRE_ENCODE_CHIP_VERSION: &str = "0.1.0";

$ grep -n "OpenAiChat|openai-chat" v3/crates/routecodex-v3-protocols/src/sealed_harvest.rs
（空输出）
```

`V3SealedWireProtocol` 仍是 3 变体（`Anthropic` / `Responses` / `CodexResponses`），无 `OpenAiChat`。即「先镜像对齐、再升 0.2.0、再接 body」的前置**一步都没做**。若此时直接接 0.2.0 产物，`openai-chat` 会先吃 `-2 InvalidTable`，且 Rust 侧 6 处结构镜像与 artifact 不同步 → `-2/-3` 或**静默丢字段**（工具 schema 变 null、图片丢失、system 丢失）。

**GAP-3：sse-decode 永久不能做唯一裁决者。**
- 未知事件落 `_ =>` → `provider.parse` 失败（芯片 `src/lib.rs:402-416`），而生产专门容忍这些尾帧（`is_v3_responses_settlement_tail_frame`、`is_v3_openai_chat_ping_tail_frame`、`is_v3_provider_sse_transport_keepalive_data`）。
- `content_filter` 被芯片判失败，而生产当合法终态。
- 两项在 `SseDecodePolicyTable` 层**没有任何开关**，属不可绕阻塞 → 只能旁路校验（观测不回写）。

**GAP-4：3 颗芯片判定「不接」，且零命中已确认。**

```
$ grep -rn "rule-gate-chip\|inference-budget-chip\|inference-hygiene-chip\|rule_gate_chip\|budget_chip\|hygiene_chip" --include=*.rs v3
（空输出）
```

`rule-gate`（现有已是表驱动纯 Rust，语义不可 1:1）、`budget`（无平行实现，接入即死芯片）、`hygiene`（`HygieneMessage` 无扩展位，会静默丢 `routecodex_chat_extension`）。

### 1.3 小结

「共用芯片」目前是**能力已就绪、接线未发生**。要真正走通，最短路径是：

1. 先做阶段 A（`sealed_harvest.rs` 单文件：升版本常量 + 加 `OpenAiChat` 变体 + 加 policy 行 + 6 处结构镜像对齐，签名不变）；
2. 再做 wire-encode **body-only** 接线（唯一调用点，签名不变，5 个现有集成测试直接捕获 `captured_url`/`captured_body` 即验收）；
3. **URL 接线必须放弃**——已被 `anthropic_relay_mixed_pool_failover_integration.rs:202/214/225`、`:294/:374` 决定性证伪（真实 `base_url` 无 `/v1` 时芯片会改写 URL）。

验收必须用**负向证据**：`APPSDK_SEALED_CHIPS_DIR=<空目录>` 时目标集成测试必须变红。任何 `assert_eq!(eval_count, 1)` 形式的自证**无效**，因为 inspect 探针已经在生产可达路径里跑了芯片。

---

## 2. 治理：通了吗

### 2.1 实测（main `b1e69129c`）

```
$ chip-netlist build --root . --strict --require-registry
EXIT=2

summary: files_scanned=731, circuits=18, chips=50, registered_chips=0,
         objects=12, relations=15, sealed_refs=2, topology_errors=0,
         registry_errors=1, reuse_errors=1, spec_warnings=6,
         empty_cold_circuits=11, single_chip_circuits=1, reused_step_fns=0
```

（wave7b 工作树同命令同结论：`files_scanned=727`，其余一致。）

### 2.2 逐条 GAP

**GAP-5（阻断级）：`MISSING_CHIP_REGISTRY` —— 注册表为空。**

```
$ grep -rn "@table:chips" --include=*.rs v3 | wc -l
0
```

`registered_chips=0`，`tier_counts = {L0:0, L1:0, L2:0}`。全仓 50 颗芯片**一颗都没登记**。

**GAP-6：转绿不是「加 3 行」。**
`chip-netlist:1007` 的 `if chip_registry:` 是总开关：为空只报 1 条；一旦非空立刻启用 `:1084` 的双向校验，现有 **18 个 circuit id** 漏一个多一条 `UNREGISTERED_CHIP`。
→ `--require-registry` 转绿的**最小正确行集 = 18 条 circuit + 3 条 sealed 芯片**。

**GAP-7：三颗 sealed 芯片不得标 `L0`。**
`--enforce-reuse` 下每条 `L0` 需被 ≥2 条不同电路引用（`UNDERUSED_L0_CHIP` `:1076`）。三颗各挂 1 条电路 → 必须 `L1`/`L2`。且**不能先给不接的芯片建注册行**（会踩 `DEAD_REGISTERED_CHIP` `:1051`）→ 顺序必须是「先接线，再随同提交建对应 circuit 行」。

**GAP-8：`SINGLE_CHIP_SHELL` 空壳 1 条未清。**

```
v3.operation_runner.error.error_err06_client_projected
  v3/crates/routecodex-v3-runtime/src/operation_runner/error_decision.rs:126
  wraps only 1 chip; call the pure function directly instead of StaticChain
```

**GAP-9：`empty_cold_circuits = 11 / 18`（61%）。**
18 条电路里有 11 条的 cold slot 是 `()`——即纯热态计算、没有冷表。按「冷表只放协议与策略常量」的分层纪律，这批电路的策略常量目前硬编码在 Rust 里，未进冷表。

**GAP-10（最严重）：治理工具根本没进 CI。**

```
$ grep -rln "chip" .github/workflows/
（空输出，三个 workflow：release.yml / swift-engine.yml / test.yml 均零命中）

$ python3 -c "...package.json scripts 含 chip/netlist 的键..."
（空输出）
```

`chip-netlist` / `chip-change-gate` 只存在于 `~/.local/bin`，**仓库里没有任何脚本引用它们**。→ 治理现状是「手工可跑、无法防回归」。即使把注册表补齐转绿，也没人能保证下一次 PR 不把它弄红。

**唯一干净项**：`topology_errors = 0`（拓扑面无错误）。

---

## 3. 大芯片拆小芯片并共用：现在到哪一步

### 3.1 大芯片本身拆不动

sealed 芯片是**单体 WASM ABI**（`chip_abi_version` / `chip_alloc` / `chip_dealloc` / `chip_eval(6×u32)->i64`），内部没有可组合的子芯片边界。`inference-wire-encode-chip` 一个产物同时负责 URL + headers + body + stream + 工具名 + system block——想拆成「URL 芯片 / body 芯片 / tool 芯片」需要**回到 appsdk 仓改芯片源码并重新 seal**，不是 routecodex 侧能做的。

### 3.2 纯 Rust 电路侧：零复用（实测）

```
reuse_metrics:
  total_circuits: 18
  total_chips: 50
  unique_step_fns: 50        ← 50 颗芯片，50 个不同的纯函数
  reused_step_fns: 0         ← 没有任何纯函数被 ≥2 条电路引用
  reused_chip_ids: 0         ← 没有任何 chip id 被 ≥2 条电路引用
  single_chip_circuits: 1
  two_chip_circuits: 4
  empty_cold_circuits: 11
  l0_reuse_fanin: {}         ← 空
```

**50 颗芯片的 fan-in 全部等于 1。** 每条电路自带一套私有芯片，电路之间零共享。

### 3.3 GAP-11：没有共享芯片的载体

```
$ ls v3/crates | grep -i "chip|appsdk|shared"
（空输出）
```

- 无共享芯片库 crate。
- `Chip::new(...)` 在 `v3/crates/*/src` 分散定义 **63 处**。
- `CompositeChip` 只在各领域 crate 内部使用（config / runtime / target / virtual-router 各自实现），没有跨领域组合。

### 3.4 GAP-12：语义上确实存在可共用候选，但没有抽象层

按领域看，至少这些语义在多个电路里重复出现，是可拆可共用的候选：

| 语义 | 当前分布 | 可共用性 |
|---|---|---|
| 表驱动裁决（match_*_rule → project_*_plan） | `plan_mode_fsm` / `refill_fsm` / `request_fsm` / `error_decision` 各写一套 2 芯片链 | 高（4 处同构） |
| 协议归一（wire protocol / cold table 选择） | `sealed_harvest` / `route_chip` / `select_chip` | 中 |
| 工具名编解码（`NamespaceToolIdentityRegistry` ↔ `wire_to_internal_tools`） | runtime / protocols 两处 | 中 |
| 错误分类（provider failure → 规则行） | `hooks.rs` / `error_decision.rs` / `precompiled.rs` | 中 |

但**目前没有任何一层能承载这种复用**：`@table:chips` 的 `Tier`/`Owner`/`ColdPolicy`/`SealedRef` 字段正是为这件事设计的，而它现在是空的。

### 3.5 顺序建议（重要）

拆分/共用**必须排在治理之后**，原因是：`chip-netlist --enforce-reuse` 的 `UNDERUSED_L0_CHIP`（fan-in ≥2）、`DEAD_REGISTERED_CHIP`、`reused_step_fns` 三个指标**本身就是复用度量**。先建注册表 → 有了度量 → 才知道哪颗芯片值得共用、拆到哪一层。反过来做，等于没有度量盲拆。

推荐序列：

1. **阶段 A**：`sealed_harvest.rs` 镜像对齐（1 文件，签名不变）—— 解锁 wire-encode body 接线。
2. **wire-encode body-only 接线** + 负向验证（`APPSDK_SEALED_CHIPS_DIR` 指空必变红）。
3. **`@table:chips` 首版**：随步骤 2 同提交，建 2 条 sealed 注册行（`L1`）+ 对应 2 条 circuit 行；同时清掉 `error_err06` 单芯片空壳。
4. **接 CI**：把 `chip-netlist build --root . --strict --require-registry` 加入 `.github/workflows/test.yml`，并写 `package.json` 的 `verify:chip-netlist`。**这一步不做，前面全部白做。**
5. **注册表补全至 18 circuit + 3 sealed**，`--require-registry` 转绿。
6. **开 `--enforce-reuse`**，从「表驱动裁决 2 芯片链」这个 4 处同构点开始提取共享芯片，用 `l0_reuse_fanin` 度量收益。
7. **sse-decode 旁路接线**（只能旁路，见 GAP-3）。
8. 大芯片往小芯片拆 —— 需回到 appsdk 仓，routecodex 侧只提供度量与验收。

---

## 4. GAP 汇总表

| ID | 层 | GAP | 严重度 | 可自决 |
|---|---|---|---|---|
| GAP-1 | 数据面 | sealed 芯片生产零调用，仅 inspect 探针 | **阻断** | ✅ |
| GAP-2 | 数据面 | 阶段 A 镜像对齐未做（main + wave7b 都没有） | **阻断** | ✅ |
| GAP-3 | 语义 | sse-decode 未知事件/content_filter 无 policy 开关，不能做唯一裁决者 | 不可绕 | ❌ 需设计让步 |
| GAP-4 | 语义 | 3 颗芯片（rule-gate/budget/hygiene）判定不接 | 已决 | — |
| GAP-5 | 治理 | `@table:chips` 全仓 0 声明 → MISSING_CHIP_REGISTRY | **阻断** | ✅ |
| GAP-6 | 治理 | 转绿最小行集 = 18 circuit + 3 sealed，非「加 3 行」 | 高 | ✅ |
| GAP-7 | 治理 | 三颗 sealed 只能 L1/L2；不能先注册不接的芯片 | 中 | ✅ |
| GAP-8 | 治理 | `error_err06` 单芯片空壳未清 | 低 | ✅ |
| GAP-9 | 治理 | `empty_cold_circuits=11/18`，策略常量未进冷表 | 中 | ✅ |
| GAP-10 | 治理 | `chip-netlist`/`chip-change-gate` **未进 CI、无 npm 脚本** | **阻断** | ✅ |
| GAP-11 | 拆分 | 无共享芯片 crate；`Chip::new` 分散 63 处 | 中 | ✅ |
| GAP-12 | 拆分 | 50 芯片 fan-in 全 1，`reused_chip_ids=0` | 中 | ✅ |
| GAP-13 | 拆分 | 单体 WASM ABI 无法在 routecodex 侧拆解 | 外部依赖 | ❌ 需 appsdk |

---

## 5. 本轮未验证（诚实边界）

1. 未编译、未跑 `cargo test`（只读约束）——所有 Rust 行为结论来自源码阅读。
2. `first_token_ms` / `duration_ms` 在芯片 hot 槽所需的生产采集点未定位。
3. `@table:chips` 解析路径按 `table_tool.py` 源码阅读确认，**未实测**（需写文件，超只读授权）。
4. 0.1.0/0.2.0 sealed 产物与构建源 commit 未做字节级核对，仅 conformance PASS 间接确认。
5. 「线上多少 provider 会踩 B16 `/v1` 分歧」未量化。
