# BUG-0009 · 四协议失败投影差异矩阵与最小消融（真实基线取证）

原始差异取证基线（实施前，双向确认）：`git rev-parse origin/main` = `bd29b51187c86137bb3b72beba177b6b9ba75ef3`；
`.git/refs/remotes/origin/main` 同值。逾期 `packed-refs` 条目 `a4b9b37d8` 已过期，不采信。
候选已 rebase 到的主线：`4ca422fafaffa27114d7393c91db6570bbb103ab`；复核时远端 `origin/main` 已继续前进至 `1904ca826e2c5443de2f1d6fc669d2386ee39251`。
PR #750 的远端 head 仍是原始 `075867ce9837f6fcf59073cd7d7fce62d0314602`；rebase 后本地候选 HEAD 为 `aaa298435111254e2d90f59dcc3fd47ff6344aeb`，与原提交 patch-equivalent。
隔离工作树：`/private/tmp/bug0009-failure-projection`，分支 `codex/bug0009-failure-projection-20261208`。

本文所有未加说明的行号都以**原始差异取证基线 `bd29b5118`** 为准；候选 rebase 后这些行号会漂移（例如 Responses 两处由 954/1160 变为 933/1139）。

## 一、真实分布（实测 file:line，非票面行号）

`assemble_failure_output` 生产实现只有 **3 份**，全部是 `V3RelayProtocolCodec` trait 实现：

| 协议 | assemble_failure_output | 转调目标 |
|---|---|---|
| Gemini | `codecs/gemini/gemini_relay_runtime.rs:473` | 本文件 `provider_failure_output:1046` |
| Anthropic | `codecs/anthropic/anthropic_relay_runtime.rs:812` | `anthropic_relay_runtime_helpers.rs:409` |
| OpenAI Chat | `codecs/openai_chat/openai_chat_relay_runtime.rs:1489` | `openai_chat_relay_failure_output.rs:3` |
| Responses | **不存在** | — |

票面第四份 `responses_relay_failures.rs` 并非 `assemble_failure_output`，而是自由函数
`provider_failure_output_with_observation:689`。实测 `impl V3RelayProtocolCodec` 只有 gemini:262 /
anthropic:442 / openai_chat:1239 三处，Responses 无该 trait 实现。共同 trait 声明位于
`skeleton/relay_runtime_core.rs:1019`，不计作第四份生产实现。

## 二、4 份 provider_failure_output 差异矩阵

共同项（4/4）：
- fault 分支 `status: 599` + `sdk_fault_terminal_evidence(...)` + `error_chain: None`
  + `diagnostic_source: Some(*fault.policy_failure)` + `diagnostic_cause: fault.original_source.map(|s| *s)`
- 投影分支 `status: projected.status` + `terminal_disposition: failure.terminal_disposition`
  + `error_chain: Some(projected.chain.to_vec())` + `push("V3Error06ClientProjected")`
  + `diagnostic_source: Some(projected.diagnostic_source)` + `diagnostic_cause: None`

真实差异项（逐条，禁止抹平）：

| # | 差异 | Gemini | Anthropic | OpenAI Chat | Responses |
|---|---|---|---|---|---|
| D1 | 客户端 body 字段 | `client_body` | `client_response` **与** `client_body` 同时设置 | `client_body` | `client_body` |
| D2 | `error_class`/`error_detail` 侧信道 | 无 | 无 | **有**（投影分支额外填充） | 无 |
| D3 | observability | 固定 `None` | 固定 `None` | 固定 `None` | **保留 `failure.observability` 并改写** `response_status="error"`，`provider_status`/`provider_id` 仅在 None 时回填 |
| D4 | attempt 观测 | `provider_failure_attempts` | `provider_failure_attempts` | `provider_failure_attempts` | 无此字段；改为 `stream_observation` 入参直通 |
| D5 | Responses 独有字段 | — | — | — | `finalized_response` / `protocol_direct_handoff` / `request_execution_control` 全 `None` |
| D6 | 输入结构 | 共享 `V3RelayProviderFailure` | 同 | 同 | 独立 `V3ResponsesRelayProviderFailure`（字段集不同：`policy_error_type`/`policy_error_message`/`provider_id`/`matched_policy`/`response_processing_code`） |
| D7 | `expect` 文案 | terminal Gemini | terminal Anthropic | terminal OpenAI Chat | terminal Responses |

**结论**：这 4 份不是同义重复，而是 4 个协议输出类型上的适配器。共享的是「envelope」（约 4/12 字段），
差异是协议 wire 与侧信道语义本身。合并只能靠共享 DTO 或 builder trait —— 两者都是 AGENTS.md
明令消融的冗余合同与包装层，违反最小必要性。**判定：不合并整份实现**（不引入共享 DTO/trait），只抽出协议无关的纯装配判定到单一 owner 模块（见第七节）。

## 三、票面两条「terminalize 等价路径」前提不成立

- `relay_runtime_shared.rs:1164 terminalize_provider_failure`：**生成**终态（选源、构造 Error01、
  调投影、写 `terminal_projection`/`terminal_disposition`）。
- `provider_failure_runtime_policy.rs:303 finish_v3_relay_error_projection`：**消费** Error06 SDK
  的 `Result`，把 `Ok(None)` 与 `Err` 转成 typed operator fault（`relay_error_projection_nonterminal`
  / `relay_error_operator_sdk_failure`）。

前者调用后者（经 `project_v3_relay_error_source`），是先后依赖而非等价分叉。**不构成重复实现**，
无需消融；后者属 BUG-0005 在途写域，本线不改。

## 四、票面「6 处 ProjectExternalHttp 构造点」全部是测试代码

精确扫描（Rust 词法感知的 `#[cfg(test)]` 区域计算，非前缀启发式）确认（行号为**原始取证基线 bd29b5118**；候选提交本身使多处行号前移，实测 954/1160→933/1139、1152→1135、821/837→803/819、279→258，`relay_runtime_shared.rs` 仍为 1818）：

| 位置 | 所属测试模块 | `#[test]` 函数 |
|---|---|---|
| gemini_relay_runtime.rs:1152 | `mod tests` (1109..1388) | `relay_error_operator_fault_projects_internal_599_without_client_error` |
| anthropic_relay_runtime_helpers.rs:821 / 837 | `mod tests` (711..1064) | 同名用例 |
| openai_chat_relay_failure_output.rs:279 | `mod tests` (111..325) | 同名用例 |
| responses_relay_failures.rs:954 | `mod tests` (825..1531) | 同名用例 |
| responses_relay_failures.rs:1160 | 同上 | `responses_relay_provider_http_400_derives_external_code_from_status` |
| relay_runtime_shared.rs:1818 | `mod tests` (1494..1860) | `terminalizer_uses_real_http_status_after_internal_projection_status_changes` |

**生产 `ProjectExternalHttp` 构造点 = 1 处**：`routecodex-v3-error/src/lib.rs:1373`
`provider_terminal_disposition_for_source`，本任务无权修改（跨 crate，且属错误中心唯一判定 owner）。
故「6 处判定收敛」是审计误报，无可消融对象。

## 五、真正可消融的一项：Responses 文件内 5 处 terminalize settle 重复

`responses_relay_failures.rs` 的 5 处 fault 收口逐字相同（6 行）：

```
failure.terminal_disposition = Some(
    crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
        failure.terminal_disposition.take(),
        last_external_http,
    ),
);
```

位置（改前）：371（with_source 现存 fault 守卫）、401（with_source 投影 Err）、
420（plain 现存 fault 守卫）、462（plain 源构造 Err）、493（plain 投影 Err）。

改动：提取文件私有 `fn settle_fault_terminal(&mut failure, last_external_http)`，
5 处调用点改为单行调用。语义逐字等价（同一表达式、同一 `take()` 顺序、同一 witness 移动路径）。
净减 18 行。**唯一 owner**：typed operator fault → terminal disposition 的收口点，
此前在该文件内有 5 个副本，任何约定变更都要同步 5 处。

## 六、残余（本线无法闭合）

1. **Responses 3 参数 `provider_failure_output` 转发层**（`_candidates_remaining` 前缀下划线 = 参数被丢弃）：
   有 14 处生产调用点在 `codecs/responses/responses_relay_runtime_inner.rs`（BUG-0008 独占写域），
   本线无法同步改签名，保留。
2. **两条 terminalize 路径**：经核实为先后依赖非重复，不需要处理；`finish_v3_relay_error_projection`
   属 BUG-0005 写域，不改。
3. **6 处 ProjectExternalHttp**：全部为测试代码，生产仅 1 处且属错误中心，无误报可修。
4. **共享 policy / skeleton 内的终态资格与 SDK fault 收敛**：属 BUG-0005（`provider_failure_runtime_policy.rs`）
   与 BUG-0008（`hub_v1/skeleton/**`）在途写域，本线零改动，等两线合流后再评估。

## 七、已完成的跨协议消融（本线独占文件内）

新增唯一 owner 模块 `hub_v1/relay_failure_output.rs`（经 `hub_v1.rs` 单行 `#[path]` 挂载；
实测 `hub_v1.rs` 无任何在途分支争用），承载四协议共同的「fault 优先 / 否则 Error06」装配判定：

- `RelayFailureOutput`：协议无关信封（status / terminal_disposition / body / node_trace /
  error_chain / diagnostic_source / diagnostic_cause / error_class / error_detail）。
- `assemble_relay_failure_output(fault, projection, disposition, trace, missing_projection)`：
  fault 分支固定 599 + `sdk_fault_terminal_evidence(disposition, None)` + 空 body + 无 chain；
  否则 `expect(missing_projection)`（各协议保留**各自原文**）→ 追加一次 `V3Error06ClientProjected`。

四个调用点改为「取信封 → 映射进各自输出类型」：

| 协议 | 文件 | 差异如何保留 |
|---|---|---|
| Gemini | `codecs/gemini/gemini_relay_runtime.rs` | body → `client_body` |
| Anthropic | `codecs/anthropic/anthropic_relay_runtime_helpers.rs` | body 同时写 `client_response` 与 `client_body:Json` |
| OpenAI Chat | `codecs/openai_chat/openai_chat_relay_failure_output.rs` | 额外消费 `error_class`/`error_detail` |
| Responses | `responses_relay_failures.rs` | 保留 `failure.observability` 并在 `out.error_chain.is_some()` 时改写（不用 status==599 判支） |

消融前后：4 份各自 43/45/49/59 行的重复分支 → 4 个纯映射 + 1 份 66 行共享判定模块。
未引入 builder trait、未新增 terminalize 入口、未改任何共享入口签名。

字节保真证据：`cargo test -p routecodex-v3-runtime --lib` 1578 passed / 0 failed（与基线同数）；
两个变异自证均被捕获——(a) 删 `V3Error06ClientProjected` 锚点 → 1 failed；
(b) fault 分支改为硬编码 `NoResponse` → **4 个协议的同名用例同时红**，证明该模块真被四协议共用。
