# Retained-bug raw receipts (2027-01-02)

These archives preserve original synthetic loopback output before owned worktree cleanup. No live provider traffic, credentials or Qwen samples are included. `Bearer sk-mock-p1` in harness requests is a fixed synthetic fixture credential, not a provider key. Machine-local paths and ephemeral loopback ports are retained for provenance.

- `terminal-receipts.tar.gz`: original `terminal/red-stream`, `red-buffered`, `red-health` failures; `final-*` initial green observations; `review-*` rerun output after review corrections; gate logs and exit records; isolated complete-harness runs `run-20270102T035209Z-18480` and `run-20270102T040327Z-78999`.
- `bug0011-receipts.tar.gz`: original isolated public-entry run `bug0011/run-20270102T033345Z-74514`. Other BUG-0011 gate stdout was already removed by its worker; the report states that limit. This archive does not restore missing output.

Read without extraction: `tar -xOf terminal-receipts.tar.gz terminal/red-health.log` and `tar -xOf terminal-receipts.tar.gz terminal/review-health/inspect.json`. List: `tar -tzf terminal-receipts.tar.gz`.

Review corrections remove duplicate buffered SSE parsing and the `.ok()` discard. The existing fold API delegates to the same parsed-events fold. The public fixture registers upstream close, thread join and shutdown in `ExitStack` before config setup. These callbacks run even if child cleanup raises.

After corrections: workspace lib/bin tests, build, all three public failure probes, AST, table standard/audit, chip-netlist, complete project harness, payload/control and contract guards exited 0. `appsdk verify v4` initially failed because editing reset the helper executable bit; restoring its executable mode produced exit 0. Root `appsdk verify .` remains the previously recorded `REQUIREMENTS_INVALID`; no all-gates-green claim is made. See candidate report for behavior and historical limits. No production install/restart is asserted.
