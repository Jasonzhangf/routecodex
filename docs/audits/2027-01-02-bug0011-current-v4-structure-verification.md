# BUG-0011 — current V4 structure verification

## Scope and decision

Baseline: `c096ea243fd0d67106739b09b51eef116e5cce0c` (main). Verification date: 2027-01-02 UTC.

Read the project CHARTER, root/V4 AGENTS, the 2027-01-01 validity audit, and the exact ledger object `BUG-proj--Users-fanzha-0011`, filtered again by `projectId == proj--Users-fanzhang-Document`. Its status was `reopened`, severity `p2`. Its description and latest substantive evidence identify V3-specific structures; the last six-class review was against `20aaa021f4` and `909370982e`, not V4.

No current production defect from those anchors was reproduced. No product change is justified by this check. This is not a whole-repository unused-public-API certification, nor a claim that all structure debt in V4 is absent. Keep final ticket disposition with the parent owner. Do not use this result to close 0040, 0048, 0053 or 0054.

## Reproduction and replacement owners

| Original item | Current evidence | Result |
| --- | --- | --- |
| Giant governed/core/shared files with mixed refill and hook ownership | V4 AST gate reports maximum 971 lines at `skeleton/v4-runtime/src/driver.rs`. Continuation has its own circuit at `v4/operators/v4-protocol/src/continuation_circuit.rs:222`; driver consumes it at `v4/skeleton/v4-runtime/src/driver.rs:300,832`. Protocol settlement is owned by `v4/operators/v4-protocol/src/chat_settle.rs:378`. | Original giant-module anchors are retired. Replacement owners and the current size gate were checked, not inferred from missing V3 paths alone. |
| Production `include!`, cross-directory `#[path]`, glob exports | `git grep -n -E 'include!|#\[path|pub use .*\*' -- v4 ':!v4/Cargo.lock'` returns only three test paths. Each is immediately preceded by `#[cfg(test)]`: `stream_translate.rs:817-819`, `candidate_plan.rs:740-742`, `provider_ops.rs:685-687`. All three paths name sibling test files, not cross-directory production fragments. | No current production occurrence of the reported pattern. No include-driven provider policy fragments. |
| Server's four parallel handler muscles | `v4/skeleton/v4-runtime/src/server.rs:283` owns `dispatch_http_proxy`; `:348` binds JSON protocol routes; Gemini uses it at `:387`; `:406-424` declares the router. `v4/skeleton/v4-runtime/src/driver.rs:540` owns the shared contextual execution entry. Images and WS have explicit separate endpoint owners, not the retired endpoint_handlers/executors/non_responses/frames stack. | Original competing server stack not reproduced. HTTP/SSE/WS entry checks passed in isolation. |
| Ungated config parse/validate/build/publish exports | `v4/config/v4-config/src/publish_circuit.rs:368-395` binds typed stages in one circuit. Stage functions are private (`:264-267`, `:281-284`, `:319-322`, `:354-357`). Stage objects have private fields and crate-private constructors at `manifest.rs:99-157`; final publication is crate-private at `:183`. | Public typestate names do not allow calling stages out of order or constructing a published manifest. No stage-order defect reproduced. |
| Duplicate SSE entry and specific dead V3 exports | `v4/operators/v4-protocol/src/stream_translate.rs:100-153` owns the streaming translator with a decoder table at `:33-36`. `chat_settle.rs:404` owns `format_sse_frame`; real consumers are `driver.rs:52`, `server.rs:312`, `ws.rs:66`. | Replacement entry and consumers verified. Do not confuse buffered folding with a duplicate incremental decoder, or remove public types on zero direct-text references alone. The retired six V3 payload types are not a current V4 deletion target. |
| Tests embedded in production | The cited `v4/operators/v4-protocol/src/lib.rs:52-53`, `v4/config/v4-config/src/lib.rs:41-42` and `v4/operators/v4-transport/src/lib.rs:30-31` are all guarded by `#[cfg(test)]`. | Correction to the 2027-01-01 audit: these examples establish ordinary test-only unit modules, not production functions sourced from test files. The old ticket included a real production function in a test support fragment; that is a different condition. Neither current AGENTS nor the ticket requires moving every conventional Rust unit test. |

Worker execution report (original stdout and exit code were not independently reviewed): `nn-code unused --repo . --scope v4 --symbol ConfigParsed,ConfigSchemaValidated,ConfigResourceRegistry --language rust --ignore-tests --include-public-api --compact` returned `status=achieved`, `inUseCount=3`, `unusedCount=0` (exit 1 means not all unused). Its first witnesses are root re-exports, so this is not proof of external consumers. Direct source inspection confirms these are needed typed circuit intermediates in `publish_circuit.rs`; no deletion or visibility change was made on that evidence.

## Commands and observed results

The table below records the worker's execution report. The reviewer did not independently review original stdout or exit codes for the cargo, AST, table, chip, or node gates. Original stdout/stderr for these gates was removed during scratch cleanup and is not available for independent review. No full gate rerun was performed for this documentation-only receipt.

Independent review covered source ownership and `cfg(test)` guards; the isolated public-entry `summary.json`, exit-code records and raw abort artifacts; and candidate plus real-main root AppSDK invocation records. This scope does not establish the other gates' raw output or exhaustive public-export liveness. BUG-0011 remains `reopened` pending parent disposition.

Run from the exclusive worktree `bug0011-v4-20270101`:

| Command | Actual result |
| --- | --- |
| `cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins` | Exit 0; all executed test binaries passed. Transport tail: `13 passed; 0 failed`. |
| `cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4` | Exit 0; `status: pass`, `violation_count: 0`, `max_file_lines: 971`. |
| `appsdk verify v4` | Exit 0; `status: ok`, `reuse_status: clean`; project-layout evidence only. |
| `table_tool.py check-standard --root v4 --strict` | Exit 0; `Table Standard v1 Check: PASS`, `Findings: 0`. |
| `table_tool.py audit --root v4 --live --check-code --strict` | Exit 0; warnings include pre-existing ErrorSettlement numeric decision-op labels at backoff_policy.rs:25-27. Not a warning-free claim. |
| `chip-netlist build --root v4 --strict --require-registry --enforce-reuse --enforce-zero-branch` | Exit 0; `topology_errors: []`, `zero_branch_errors: []`, `zero_debt: false`. |
| `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all` | Exit 0; retained `summary.json` has `status: pass`. CLI config validation, ontology, four-protocol HTTP/SSE, WS, Direct/Relay, failover and isolated lifecycle entries passed. |
| `node scripts/architecture/verify-agent-p0-payload-control-guard.mjs` | Exit 0; `ok (3 entry surfaces)`. |
| `node scripts/architecture/verify-agent-contract-drift.mjs` | Exit 0; `ok (3 requirement version references, 13 contract surfaces)`. |
| `appsdk verify .` | Exit 1, `REQUIREMENTS_INVALID`, both in the candidate and the unchanged real main checkout. This root-level existing failure remains unresolved; do not report all project gates green. |

`table_tool.py` above is the installed `~/.agents/skills/table-driven-architecture/scripts/table_tool.py`.

Root AppSDK raw invocation side evidence is retained at candidate `.appsdk-control/command-invocations.jsonl:1-2` (`2027-01-02T03:33:35.534603+00:00` and `03:34:27.911242+00:00`) and unchanged main `/Users/fanzhang/github/routecodex/.appsdk-control/command-invocations.jsonl:132` (`2027-01-02T03:35:06.571248+00:00`). All three records state `outcome: error`, `error_code: REQUIREMENTS_INVALID`. A read-only `git diff -- .appsdk/project.json .appsdk/requirements.json .appsdk/goal.json` on main returned no output. These are invocation records, not retained original stdout or a diagnosis of the invalid requirement. Per review direction, neither root verification nor the unrelated full suite was rerun.

The compiler emitted a non-fatal `rust-objcopy` warning about missing `libLLVM.dylib` during debug stripping. Compilation and the executed binaries succeeded. No toolchain mutation was needed.

## Public entry receipt and limits

The isolated run was `run-20270102T033345Z-74514`. Its summary reports `status: pass`, `mock_request_count: 50`, and `abort_meta: "000 rc=52"`. The latter is the harness's expected exhausted-provider abort case, not a newly claimed repair to SSE terminal handling. Raw evidence remains under:

`v4/.appsdk-control/verification/routecodex-v4/evidence/run-20270102T033345Z-74514/`

This uses local synthetic upstreams. It does not establish remote provider health, deployment success, production replay, or a cure for 0040/0048/0053/0054. No binary installation and no production restart occurred.

## Delivery and resource ownership

Only this report is changed. All original main-checkout dirty files remain untouched. Branch: `feat/bug0011-v4-20270101`, based on `c096ea243f`. The parent coordinates receipt and merge; no push, PR or main write is performed by this worker.

The harness removed its scratch and stopped its owned mock/supervisor. Post-run `ps -p 74732,74716 -o pid=,stat=,command=` returned no processes; `v4/build-control/temp` was empty. Build scratch and local command logs are removed after this report is committed; retain the small isolated raw evidence until parent receipt. Keep the branch/commit and its worktree pending parent review/receipt, then the parent can remove this worktree and its ignored evidence. No browser, socket server or background job was opened outside the harness.

Remaining limits: root `appsdk verify .` failure; no exhaustive public-export liveness proof; parent disposition of the historical aggregate ticket; no independent review or merge receipt claimed. No necessary product repair was found in the original ticket's current applicable structure scope.
