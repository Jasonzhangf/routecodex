# V3 Managed Server Lifecycle

This review surface owns process control only. The RouteCodex V3 Runtime remains the sole request and
response business lifecycle.

Formal restart pauses new business dispatch without waiting for accepted requests
to finish. The `exec_accepted_plan` node in `v3.managed_restart` retains reversible
admission ownership, stops probe owners and performs bounded diagnostic persistence,
then executes the replacement or retains the original owner on preparation failure.
The existing five-node SESE graph needs no separate request-state transfer path.
An accepted response may still complete on its valid original connection during
preparation. Successful exec can interrupt remaining transports; clients detect that
interruption and decide whether to retry. RCC does not replay interrupted requests
or fabricate a successful completion.

Explicit shutdown seals persistence admission once and awaits terminal receipts and
writer exit without blocking runtime threads. The managed control listener remains
available for exact-owner status queries and reports `Stopping` while shutdown is
pending. Conflicting operations are rejected. After the wait expires, both stop
and start preserve a responsive owner that is still completing this shutdown.
Writer errors remain in the terminal persistence failure receipt. Emergency Drop
hands queued work to a close reaper and does not publish a successful close receipt.

```mermaid
flowchart LR
  A[V3Lifecycle01ValidatedConfig] --> B[V3Lifecycle02InstanceDeclared]
  B --> C[V3Lifecycle03OperationLocked]
  C --> D[V3Lifecycle04ChildSpawned]
  D --> E[V3Lifecycle05IdentityPublished]
  E --> F[V3Lifecycle06LiveControlled]
  F --> G[V3Lifecycle07GracefullyStopped]
```

## Resource ownership and closeout index

This index points to the existing owners and tables; it does not define new transitions.
Runtime still owns the business request/response lifecycle and outcome. Server owns admission
and client transport mechanics; lifecycle owns managed process control, and CLI invokes it.

| Resource | Existing owner / source | Closeout or handoff boundary |
| --- | --- | --- |
| TCP listener | Server's [`run_v3_listener_accept_loop`](../../../v3/crates/routecodex-v3-server/src/listener_accept.rs) | The loop exits on its shutdown signal. A failed accept is recorded and retried (immediately for `EINTR`, otherwise after a bounded pause). The lifecycle [Unix control accept](../../../v3/crates/routecodex-v3-lifecycle/src/control_plane.rs) is separate: it backs off for classified transient failures and treats other failures as fatal. |
| HTTP socket | Server's [`serve_v3_front_http_connection` and `V3StableFrontSocket`](../../../v3/crates/routecodex-v3-server/src/restart_handoff.rs); [`V3FrontTransportCloseoutState`](../../../v3/crates/routecodex-v3-server/src/restart_closeout.rs) | The connection and its writer own byte-level closeout and release. On an explicit close signal, the writer attempts a bounded drain of queued bytes before write shutdown; the table covers deferred close for exec replacement, not request-frame ordering. |
| WebSocket session | Server's [`responses_websocket_session`](../../../v3/crates/routecodex-v3-server/src/websocket.rs) and [provider error event projection](../../../v3/crates/routecodex-v3-server/src/frames/ws_frames.rs) | The session owns the upgraded transport and its message loop; `websocket.rs` sends Runtime outcomes and ends the session on transport failure; `responses_websocket_provider_error_event` supplies the qualified provider error event. Exec does not promise preservation of the upgraded session. |
| Request admission | Server's [`V3ServerRequestActivityGate`](../../../v3/crates/routecodex-v3-server/src/session_admission.rs) | Dropping the maintenance guard reopens dispatch; dropping a permit releases activity. Where the response body hands the permit to the Front writer, the normal write path holds the permit through the flush attempt; transport teardown also releases it. |
| Request lease and checkpoint | Server's [`V3FrontTransportBroker`, `V3StableFrontConnection`, and `V3FrontFrameSequence`](../../../v3/crates/routecodex-v3-server/src/restart_handoff.rs); frame-sequence circuit in [`restart_handoff_chip.rs`](../../../v3/crates/routecodex-v3-server/src/restart_handoff_chip.rs) | The broker owns the registry and supplies checkpoints. `V3FrontFrameSequence` validates client sequence numbers in `V3StableFrontConnection` through the `routecodex.v3.server.handoff_sequence` table circuit. Transport closeout is owned by [`restart_closeout.rs`](../../../v3/crates/routecodex-v3-server/src/restart_closeout.rs) and the `routecodex.v3.server.front_closeout` circuit in [`front_closeout_chip.rs`](../../../v3/crates/routecodex-v3-server/src/front_closeout_chip.rs), not by request-frame ordering. Runtime does not own the socket or reconstruct a lease from payload or logs. |
| Exec handoff and managed generation | Config defines table-driven [`LIFECYCLE_FSM`](../../../v3/crates/routecodex-v3-config/src/lifecycle_fsm.rs) (`ManagedRuntimeInstance` transitions) for lifecycle operation availability; the lifecycle crate re-exports its helpers. The [control plane](../../../v3/crates/routecodex-v3-lifecycle/src/control_plane.rs), [exec adoption](../../../v3/crates/routecodex-v3-lifecycle/src/exec_restart.rs), and [restart-plan cleanup](../../../v3/crates/routecodex-v3-lifecycle/src/restart_plan.rs) own the handoff. | The control path coordinates preparation and verified adoption; restart-plan cleanup is generation-bound. In-place exec retains the process PID, not necessarily the prior control socket path or declaration identity. Use applicable control/PID nonce and generation evidence rather than assuming the in-memory supervisor survives exec. |
| CLI lifecycle commands | [`rccv3` command dispatch](../../../v3/crates/routecodex-v3-cli/src/main.rs) delegates to [`V3ManagedLifecycle`](../../../v3/crates/routecodex-v3-lifecycle/src/lib.rs). | CLI resolves arguments, dispatches, and reports observations. Managed lifecycle owns process/control resources and cleanup, including the [foreground exec](../../../v3/crates/routecodex-v3-lifecycle/src/foreground.rs) path. |

The listener comparisons are also distinct: lifecycle's [`same_managed_listener_set`](../../../v3/crates/routecodex-v3-lifecycle/src/lib.rs)
compares sorted declarations and preserves duplicate counts; exec handoff's
[`listener_sets_exactly_match`](../../../v3/crates/routecodex-v3-lifecycle/src/exec_restart.rs)
compares sets of listener tuples and collapses duplicates.

## Hooks sidecar DAG (single source, single sink)

The V3 managed lifecycle and the optional hooks sidecar share one entry and one exit
inside the managed runtime process tree. The lifecycle is the only owner of the sidecar
process group, its control socket, and its stop/cleanup. `legacy_supervisor` is an explicit
install-record declaration and is not selected by default; an enabled record without
`hooks_runtime` or with `hooks_runtime: internal_hooksd` starts the installed
`rccv3-hooksd` binary with an instance-owned `hooks-sidecar.sock` and
`hooks-sidecar-state.json`. It never shares the legacy `127.0.0.1:8787` daemon or
`~/.codex/routecodex-hooks/codexapp.sock` unless the install record explicitly names the
legacy supervisor.

```mermaid
flowchart TB
  A[V3Lifecycle04ChildSpawned] --> B[Read hooks install record]
  B -- malformed or unreadable --> I[Publish managed Running with hooks_unavailable:reason]
  B --> C{supervisor_enabled true}
  C -- no --> N[Publish managed Running without sidecar]
  C -- yes --> D{valid hooks_runtime}
  D -- invalid --> I
  D -- internal_hooksd or unset --> E[Resolve installed rccv3-hooksd]
  D -- legacy_supervisor --> E2[Resolve declared legacy supervisor]
  E -- missing or invalid --> I
  E --> F[Start lifecycle-owned process group]
  E2 -- missing or invalid --> I
  E2 --> F
  F -- spawn failure --> I
  F --> G[Check selected sidecar readiness; internal uses rcc-hooks-sidecar/v1]
  G -- ready --> H[Publish managed Running with sidecar healthy]
  G -- missing/crash/timeout --> I[Publish managed Running with hooks_unavailable:reason]
  H --> J[Managed status/control; sidecar events only when available]
  I --> J
  N --> J
  J --> K[Lifecycle stop / sidecar process-group stop]
  K --> L[Remove hooks-sidecar.pid, socket, state when owned]
  L --> Z[Managed lifecycle exit]
```

### Current-state notes

- The active install record now selects `internal_hooksd`. The lifecycle therefore owns a
  sidecar process group independent of the external hooks supervisor daemon and its fixed
  `8787` endpoint.
- The previous `legacy_supervisor` path could collide with an already-running external
  supervisor or try to bind `codexapp.sock` owned by another process. Internal mode does
  not use the legacy supervisor wrapper, daemon config, or `codexapp.sock` path.
- A broken install record and a missing `rccv3-hooksd` fail closed with
  `hooks_unavailable:<reason>`; the managed server remains `running`.

## Truth and cache

- `instance.json` is the authoritative declaration: deterministic config identity, executable, and
  complete aggregate listener set.
- The instance ID is stable config identity. The executable path is exact launch provenance and may
  advance to a new release snapshot only after matching `stopped|failed` truth proves the previous
  release is terminal; active, missing-terminal, or otherwise different declarations remain
  non-transferable.
- `pid.cache` is transient and useful only together with the exact instance ID and start nonce.
- `control.json` points to an owner-only Unix socket and carries no secret.
- `restart.plan.json` is a nonce-bound transient control resource used only when restart must exec a
  different current binary or force snapshot flags; the re-entered child removes the consumed plan,
  and it is never provider/client payload.
- `status.json` is an observation of starting/running/stopping/stopped/failed, not authority to take
  over a port or process.
- Before a fresh start releases listeners, it checks any previous-release transfer for the target.
  A valid transfer whose recorded previous process has exited is retired. A live or unverifiable
  owner keeps the transfer and causes an explicit refusal.

## Commands

The user-facing lifecycle commands are the old-style top-level shape:
`rccv3 start|status|restart|stop -c|--config <path>`. Without `-c`, they resolve
`~/.rcc/config.v3.toml`. They all call `routecodex-v3-lifecycle`.

`rccv3 start` is the foreground monitor path, matching old `rcc start`: it releases the configured
listener set, publishes the managed declaration, runs the server in the current process, and lets
the real runtime stdout/stderr stay visible in the current terminal. It must not print invented
`starting ...` lines or lifecycle status JSON and then exit.
Foreground `start` forces V3 server console on even if the config has `debug.log_console=false`;
startup prints the standard minimal human status line (`[RouteCodexV3] Server started on ...`),
and requests print the old-production monitor line with V3 colorization. The request monitor surface
uses the V2 shape: request start stays `▶ [endpoint] ... rawInputItems=... preparedInputItems=...`,
route selection is `[virtual-router-hit] ... req=<request> sid=<session> <route> -> <provider[key].wire_model> reason=<reason>`,
completion uses snake-case `finish_reason=...`, and usage uses
`[usage] req=<short> project=<path>:<port> route=<router-direct|router-relay>:<reason> model=<request-model>-><wire-model> ... time=i:<ms> e:<ms> t:<ms> finish_reason=...`.
Human server log files persist the same ANSI-colored lines as foreground stdout/stderr instead of
uncolored copies. The structured
`V3ServerStartup01ListenerSetPreflight` / `V3Server03HttpRequestRaw` node events remain debug/log
truth, not the foreground monitor UX.
`rccv3 start --snap` additionally forces V3 debug snapshots on for that run.

`rccv3 server start|status|restart|stop` remains accepted as a hidden compatibility namespace.
`server run-managed-child` is hidden and only executes a declaration already published by the owner.
Hidden `rccv3 server start` keeps the background managed-child behavior for scripts; hidden
`rccv3 server start --foreground` uses the same foreground managed path as top-level `start`.

## Safety boundary

- `start` preserves the old `rcc start` takeover shape for configured listener ports: it first uses
  the exact Unix control challenge and the aggregate Server handle's graceful shutdown when the
  managed owner is reachable, then tries a foreign managed listener port-scoped release for any
  overlapping configured ports, then sends SIGTERM only to explicit PIDs that are still listening on
  the configured port set, and sends SIGKILL only if those PIDs do not release the ports.
- No broad kill exists: no `pkill`, `killall`, `xargs kill`, shell PID expansion, or unscoped
  process scan is allowed. A port occupant is never treated as this instance unless the instance
  declaration/control identity matches; forced release only frees the configured listener set, and
  a foreign multi-port unmanaged PID is rejected instead of broad-killing sibling listeners.
- Resolved provider secrets remain at the Provider transport boundary and never enter lifecycle
  files, process arguments, logs, or evidence.
- SSE Transport, continuation, Anthropic Relay, Provider routing, and Error policy are outside this
  owner.

## Business listener discovery and optional admin isolation

The instance declaration keeps the complete aggregate listener set, including the optional
`admin_webui` entry, because `instance.json` and `PreviousReleaseRestartTransfer` compare listener
sets exactly across releases. `admin_webui` must not be deleted from `declaration.listeners` to
change discovery behavior.

- Lifecycle availability, stale discovery, cross-instance port release, residual PID scanning,
  orphan runtime reap, and explicit PID signal harvest all operate on business listeners only
  (`server_id != "admin_webui"`). An external process that owns only the admin port is never
  discovered as stale, never blocks start, and is never signaled.
- The explicit PID port-range guard includes an attached admin port only for the exact published
  aggregate. The declaration, PID cache, control nonce and OS process start token must agree, and
  the requested config path and full listener set must match. An extra listener outside this scope
  still causes refusal. Admin-only occupancy never introduces a PID into the signal set.
- Server-side, `admin_webui` is an optional attached listener. A missing admin router config, a
  bind-address parse failure, or a bind failure emits an explicit warning and skips admin router
  construction, AppState/background registration, and the admin listener task. Already-bound
  business listeners keep serving; a genuine business listener port conflict still fails startup
  explicitly.
- `shutdown_listener_ports` already ignores `admin_webui`, so stop/release stays aligned with the
  business-only discovery scope.

Pending issue850e916 regression tests cover this boundary with random free ports and a public
consumer only; production listeners are never touched and no CLI start/stop gate is added for this
fix. Server coverage lives in `v3/crates/routecodex-v3-server/tests/admin_webui_managed.rs`
(`issue850e916_admin_port_conflict_keeps_business_listeners_serving`,
`issue850e916_business_listener_conflict_fails_explicitly`). Lifecycle unit coverage lives in
`v3/crates/routecodex-v3-lifecycle/src/tests.rs`
(`issue850e916_admin_only_occupancy_is_not_business_unavailability`,
`issue850e916_admin_only_occupancy_is_excluded_from_residual_pids`,
`issue850e916_admin_only_occupancy_does_not_block_orphan_reap`).

## Review checklist

- [x] Config loads through `V3ConfigStore::load_snapshot_with_source_identity` and publishes a deterministic Manifest plus source identity.
- [x] Instance declaration matches config digest, executable, and all listeners.
- [x] Operation lock is exclusive.
- [x] Duplicate start matches old `rcc start`: it gracefully stops the exact live owner and starts a
      fresh managed child with the same instance ID.
- [x] Top-level `rccv3 start` stays attached as a foreground monitor and streams real runtime
      startup/request console output such as `[RouteCodexV3] Server started on ...` and
      colorized `▶ [/v1/responses] ... rawInputItems=... preparedInputItems=...`,
      `[virtual-router-hit] ... sid=... -> provider[key].wire_model reason=...`, and
      `[usage] ... project=<path>:<port> route=... model=request->wire time=i/e/t finish_reason=...`;
      status JSON is
      reserved for status/restart/stop and raw debug JSON is kept out of the monitor surface.
- [x] Top-level lifecycle commands without `-c` resolve `~/.rcc/config.v3.toml`; `--snap` forces
      debug snapshots on for the started V3 process.
- [x] Restart is one aggregate in-place exec operation: the running PID is preserved, the current binary is re-entered through a nonce-bound restart plan when needed, the control nonce is refreshed, and it is not a listener loop.
- [x] Wrong nonce/config/executable fail explicitly; occupied configured listener ports are released
      first through managed control, then foreign managed port-scoped release, then explicit listener PID SIGTERM, then explicit listener PID SIGKILL.
- [x] A stopped exact-config instance can start from the next release snapshot executable; an active
      or missing-terminal instance cannot be reaped or taken over.
- [x] State/argv/log/evidence scans contain no resolved secret.
- [x] Temporary CLI blackbox and live 5555 restart evidence both pass.
- [x] V2 5520/10000/4444 stay healthy throughout the V3 restart.
