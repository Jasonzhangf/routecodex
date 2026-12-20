//! AppSDK chip registry — the single `@table:chips` authority for RouteCodex V3.
//!
//! Every `StaticChain` circuit compiled by `#[compile_chips]` and every sealed
//! WASM chip referenced from `sealed_harvest.rs` MUST be declared here exactly
//! once. `chip-netlist build --require-registry` enforces the invariant:
//!
//! - any circuit id missing a row -> `UNREGISTERED_CHIP`
//! - any row without a matching circuit / sealed ref -> `DEAD_REGISTERED_CHIP`
//! - any duplicated id -> `DUPLICATE_REGISTERED_CHIP`
//! - tier must be `L0` / `L1` / `L2` (`L0` additionally requires a typed cold
//!   policy table and fan-in >= 2 circuits)
//!
//! Tiers are assigned bottom-up. Circuits registered here are `L1`: they are
//! project-local composition shells bound to a single owning crate, not shared
//! `L0` primitives. No row may be marked `L0` unless it is genuinely reused by
//! two or more distinct circuits.

/// One registry row. Field order and names are the `@table:chips` column order:
/// `ChipId, Tier, ColdPolicy, InPort, OutPort, Effect, Owner, SealedRef`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipRegistryRow {
    /// Circuit id (`StaticChain::bind_chips` first argument) or sealed chip id.
    pub chip_id: &'static str,
    /// `L0` | `L1` | `L2`.
    pub tier: &'static str,
    /// Typed cold policy table name; required for `L0`, empty otherwise.
    pub cold_policy: &'static str,
    /// Entry port of the circuit.
    pub in_port: &'static str,
    /// Exit port of the circuit.
    pub out_port: &'static str,
    /// `Pure` | `Read` | `Write`.
    pub effect: &'static str,
    /// Owning crate.
    pub owner: &'static str,
    /// Sealed chip reference as `chip-id@version`; empty for Rust-only circuits.
    pub sealed_ref: &'static str,
}

// @table:chips module=routecodex-v3
pub const CHIP_REGISTRY: &[ChipRegistryRow] = &[
    ChipRegistryRow {
        chip_id: "routecodex.v3.config.publish_manifest",
        tier: "L1",
        cold_policy: "",
        in_port: "config-01-file-source",
        out_port: "config-05-manifest-published",
        effect: "Pure",
        owner: "routecodex-v3-config",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.config.user_project",
        tier: "L1",
        cold_policy: "",
        in_port: "user-config-01-file-source",
        out_port: "config-02-authoring-projected",
        effect: "Pure",
        owner: "routecodex-v3-config",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.health.record_and_schedule_probe",
        tier: "L1",
        cold_policy: "",
        in_port: "health-hot-observation",
        out_port: "health-schedule-decision",
        effect: "Pure",
        owner: "routecodex-v3-provider-responses",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.hooks.intent_delivery",
        tier: "L1",
        cold_policy: "",
        in_port: "hooks-intent-delivery-input",
        out_port: "hooks-intent-delivery-plan",
        effect: "Pure",
        owner: "routecodex-v3-hooks",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.lifecycle.exec_handoff",
        tier: "L1",
        cold_policy: "",
        in_port: "exec-handoff-facts",
        out_port: "exec-handoff-decision",
        effect: "Pure",
        owner: "routecodex-v3-lifecycle",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.oauth.resolve_bearer",
        tier: "L1",
        cold_policy: "",
        in_port: "oauth-decision-facts",
        out_port: "oauth-bearer-decision",
        effect: "Pure",
        owner: "routecodex-v3-oauth",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.ontology.verify",
        tier: "L1",
        cold_policy: "",
        in_port: "verify-request",
        out_port: "verify-receipt",
        effect: "Read",
        owner: "routecodex-v3-config",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.protocol.harvest_and_seal",
        tier: "L1",
        cold_policy: "",
        in_port: "protocol-harvest-input",
        out_port: "sealed-step-envelope",
        effect: "Read",
        owner: "routecodex-v3-protocols",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.protocol.wire_encode_sealed",
        tier: "L1",
        cold_policy: "",
        in_port: "wire-encode-request",
        out_port: "encoded-wire-envelope",
        effect: "Read",
        owner: "routecodex-v3-protocols",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.route.classify_and_hit",
        tier: "L1",
        cold_policy: "",
        in_port: "route-hot-facts",
        out_port: "route-hit-decision",
        effect: "Pure",
        owner: "routecodex-v3-virtual-router",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.server.front_closeout",
        tier: "L1",
        cold_policy: "",
        in_port: "front-closeout-op",
        out_port: "front-closeout-decision",
        effect: "Pure",
        owner: "routecodex-v3-server",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "routecodex.v3.target.select_and_lease_key",
        tier: "L1",
        cold_policy: "",
        in_port: "target-bucket-hot-snapshot",
        out_port: "target-lease-outcome",
        effect: "Pure",
        owner: "routecodex-v3-target",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "v3.error.map_provider_failure",
        tier: "L1",
        cold_policy: "",
        in_port: "provider-failure-facts",
        out_port: "provider-failure-source-plan",
        effect: "Pure",
        owner: "routecodex-v3-runtime",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "v3.operation_runner.error.error_err02_to_error_err05",
        tier: "L1",
        cold_policy: "",
        in_port: "error-source",
        out_port: "error-execution-decision",
        effect: "Read",
        owner: "routecodex-v3-runtime",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "v3.operation_runner.error.error_err06_client_projected",
        tier: "L1",
        cold_policy: "",
        in_port: "error-execution-decision",
        out_port: "internal-error-outcome",
        effect: "Read",
        owner: "routecodex-v3-runtime",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "v3.operation_runner.policy.execution_mode",
        tier: "L1",
        cold_policy: "",
        in_port: "execution-mode-context",
        out_port: "execution-mode-decision",
        effect: "Pure",
        owner: "routecodex-v3-runtime",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "v3.operation_runner.policy.refill_continuation",
        tier: "L1",
        cold_policy: "",
        in_port: "refill-round-context",
        out_port: "refill-transition-plan",
        effect: "Read",
        owner: "routecodex-v3-runtime",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "v3.operation_runner.policy.request_execution",
        tier: "L1",
        cold_policy: "",
        in_port: "request-execution-context",
        out_port: "request-execution-plan",
        effect: "Pure",
        owner: "routecodex-v3-runtime",
        sealed_ref: "",
    },
    ChipRegistryRow {
        chip_id: "inference-sse-decode-chip",
        tier: "L1",
        cold_policy: "",
        in_port: "sse-data-lines",
        out_port: "decoded-message",
        effect: "Pure",
        owner: "routecodex-v3-protocols",
        sealed_ref: "inference-sse-decode-chip@0.2.0",
    },
    ChipRegistryRow {
        chip_id: "inference-wire-encode-chip",
        tier: "L1",
        cold_policy: "",
        in_port: "wire-encode-request",
        out_port: "encoded-wire-envelope",
        effect: "Read",
        owner: "routecodex-v3-protocols",
        sealed_ref: "inference-wire-encode-chip@0.2.0",
    },
];
