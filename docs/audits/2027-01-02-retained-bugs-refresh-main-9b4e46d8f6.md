# Retained bugs on main 9b4e46d8f6 — refresh

## Boundary

Baseline `9b4e46d8f6a8df0116324b1ea0ff9ebf5db8a219` equals `origin/main` at check time. `ad476ccb1d` is an ancestor; its terminal transport/SSE fixes and the prior `0053/0054` corrections are not reimplemented. The starting directory is not a Git repository; the real checkout is `/Users/fanzhang/github/routecodex`. Existing main dirty files and the two sibling worktrees remain untouched.

This refresh uses an exclusive worktree created with `wt-new bug0011-governance`. No product code changed. Bug ledger filtering remains local by exact `projectId == proj--Users-fanzhang-Document` and `kind == bug`; global/other-project records are excluded.

## BUG-0011 / root governance

Current source reproduces none of the V3-specific structures named in the original ticket as a production defect. The current AST gate passes with zero violations and max file 691 lines (`webui/app.css`). Production `include!` is absent. The remaining `#[path]` hits are sibling source/test modules under `v4/`; each test path is guarded by `#[cfg(test)]`. `cfg(test)` unit modules are not production functions sourced from test fragments. The earlier structural verification report is retained at `docs/audits/2027-01-02-bug0011-current-v4-structure-verification.md`.

The prior `REQUIREMENTS_INVALID` root failure is repaired by main `9b4e46d8f6` (`.appsdk/requirements.json` version 58). On this clean worktree `appsdk verify .` exits 0 with `reuse_status: clean`. On the dirty shared main checkout the same command instead reports `REUSE_CODE_DUPLICATE` for old `.worker-runs` files; those are other-owner artifacts and were neither deleted nor waived. This is not an all-project no-findings claim.

Raw commands from this worktree:

| Command | Result | Raw receipt |
| --- | --- | --- |
| `appsdk verify .` | exit 0; requirements_version 58; reuse clean | `docs/audits/evidence/2027-01-02-retained-refresh/bug0011-root-appsdk.log` and `.rc` |
| `cargo test --manifest-path v4/Cargo.toml --workspace --lib --bins` | exit 0 | `bug0011-workspace.log` and `.rc` |
| `cargo run --manifest-path v4/Cargo.toml -p v4-ast-gate -- --root v4` | exit 0; `status: pass`, zero violations, max 691 lines | `bug0011-ast.log` and `.rc` |
| `appsdk verify v4` | exit 0 | `bug0011-v4-appsdk.log` and `.rc` |
| `bash v4/.agents/skills/verify-routecodex-v4/scripts/verify-v4.sh all` | exit 0; `status: pass`, 50 mock requests, expected abort metadata `000 rc=52` | `bug0011-public.log`, `.rc`, `bug0011-public-summary.json` |

The public-entry harness used isolated HOME, scratch and loopback ports and removed its scratch/processes; the retained summary is under `docs/audits/evidence/2027-01-02-retained-refresh/`. `git diff --check` exits 0 only as the empty diff of a clean worktree (no unstaged changes); it is not a range check. The explicit range form `git diff --check 9b4e46d8f6..85fc80a458` exits 2 because retained raw logs contain trailing whitespace and a blank line at EOF (`docs/audits/evidence/2027-01-02-retained-refresh/bug0011-ast.log:15`, `bug0011-public.log:7`, `bug0011-workspace.log:7,15,23,30,37,44,51,63,70,79,87,364`). The raw logs are kept unchanged; only this report states the result.

## Remaining retained-bug boundaries

- `0040`: current installed 10000 exposes a DeepSeek route rather than the original Qwen model; the direct 8100 Qwen probe closed before headers. Missing exact historical incident request/upstream/client pairing, template/session settings and functioning exact-Qwen comparison means it cannot be closed from synthetic evidence. See `docs/audits/2027-01-02-bug0040-0048-evidence.md`.
- `0048`: source fix covers terminal transport-health accounting; original December 17 logs are outside retained 4444 record coverage. The historical failure rate, thinking/capacity cause and post-install 4444 replay are not established. No config tuning is inferred from historical prose.
- `0053`/`0054`: main contains the V4 terminal SSE fixes and synthetic public-entry probes. Source/test/public-loopback evidence is separate from install, production restart, live replay, independent review and ledger closure. Installed binaries were not rebuilt or restarted in this refresh.

## Disposition and resources

No bug is closed here. Prior candidate evidence did not provide an effective independent four-dimensional review receipt or remote merge receipt for all retained items, and the current evidence has no such review either. Ticket status remains as read from the ledger. Required next gate: independent architecture/rules/completeness/evidence review, then the repository PR carrier and remote receipt, followed by post-merge public-entry verification and owner cleanup.

Owned worktree `bug0011-governance-20270102` is the only created resource. Scratch `v4/build-control/temp` and retained `v4/.appsdk-control/verification` were removed after copying the small summary. No production process, browser or socket was opened. Shared main dirty files and sibling worktrees were preserved.
