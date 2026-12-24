#!/usr/bin/env node
// V3 architecture CI umbrella.
// Composes the V3-specific architecture gates that must run together
// as a single architecture CI entry, so .github/workflows and local
// `make verify`/release/install preconditions share the same source of truth.
//
// Sub-gate ordering: cheap pure checks first; doc/resource maps second;
// type/module/call-map third; closeout gates last. Each listed gate is an
// independent sibling; nested npm scripts retain any prerequisite semantics.
//
// Preserve each applicable sub-gate failure and report independent siblings.

import { spawnSync } from 'node:child_process';

const STEPS = [
  ['test:v3-architecture-ci-failure-aggregation-regression', 'V3 architecture CI reports all independent sibling failures'],
  ['verify:v3-contract-map-owner', 'V3 contract-map owner and lifecycle bindings remain synchronized'],
  ['verify:v3-mainline-manifest-sync', 'Generated architecture manifests remain bound to canonical call maps'],
  ['verify:v3-retired-tool-features', 'Retired Toolreason and servertool features remain absent from active source, config, maps, and CI'],
  ['test:v3-retired-tool-features-red-fixtures', 'Retired Toolreason/servertool guard mutations are rejected'],
  ['verify:v3-client-sse-head-commit', 'Server commits the client SSE head and keepalives only; the Runtime still buffers the full provider attempt'],
  ['test:v3-client-sse-head-commit', 'The client SSE transport channel owns framing, keepalives, and the committed client payload projection'],
  ['test:v3-client-transport-boundary', 'Public-entry client transport boundary behavior: head commit, exec drain, and provider terminal handling'],
  ['verify:v3-build-test-artifact-budget', 'V3 Cargo tests release owned artifacts and enforce the 2 GiB debug budget'],
  ['test:v3-build-test-artifact-budget-red-fixtures', 'V3 build artifact budget mutations are rejected'],
  ['verify:v3-resource-map', 'V3 resource-operation-map parseable + bound'],
  ['verify:v3-chip-netlist', 'V3 chip netlist topology, registry, shared L0 reuse, and zero-branch circuit purity'],
  ['test:v3-chip-netlist-red-fixtures', 'V3 chip netlist red-fixture mutations are rejected'],
  ['verify:v3-dagpipe-feature-graphs', 'V3 non-proxy feature DAG graphs validate as SESE'],
  ['test:v3-resource-relation-edge-lock-red-fixtures', 'V3 resource relation mutations are rejected'],
  ['verify:v3-provider-key-health-model-binding', 'Provider key health model identity source binding'],
  ['test:v3-provider-key-health-model-binding-red-fixtures', 'Provider key health model binding mutations are rejected'],
  ['verify:v3-provider-session-cooldown', 'Provider failure cooldown and recovery are session-isolated'],
  ['test:v3-provider-session-cooldown-red-fixtures', 'Session cooldown architecture mutations are rejected'],
  ['test:v3-provider-session-cooldown', 'Session cooldown and cross-session revive behavior'],
  ['test:v3-p5-router-target', 'Priority-first and same-priority weighted Router/Target selection'],
  ['verify:v3-module-boundaries', 'V3 declared module ownership and dependency boundaries'],
  ['verify:v3-runtime-module-dag', 'V3 runtime internal top-level module dependency graph stays within baseline'],
  ['test:v3-runtime-module-dag-red-fixtures', 'V3 runtime module dependency mutations are rejected'],
  ['test:v3-source-gate-red-fixtures', 'V3 module-boundary mutations are rejected'],
  ['test:v3-execution-control-payload-architecture-red-fixtures', 'Execution-control architecture contract mutations are rejected'],
  ['test:v3-compile-fail', 'V3 private and non-adjacent type boundaries remain compiler-enforced'],
  ['verify:v3-hub-v1-node-file-topology', 'Hub v1 node file topology symbols resolve'],
  ['verify:v3-entry-protocol-endpoint-binding', 'V3 entry protocol/endpoint binding'],
  ['verify:v3-stage-protocol-shapes', 'Direct same-protocol and Relay per-stage protocol shape contract'],
  ['test:v3-stage-protocol-shapes-red-fixtures', 'Stage-shape contract mutations are rejected'],
  ['test:v3-selected-provider-model-binding-red-fixtures', 'Selected provider/model binding mutations are rejected'],
  ['verify:v3-protocol-conversion-field-parity-ci', 'V3 protocol conversion parity aggregate gate'],
  ['test:v3-normalization-payload-logic-boundary-red-fixtures', 'Normalization boundary mutations are rejected'],
  ['verify:v3-hub-relay-runtime-closeout', 'V3 hub relay runtime closeout'],
  ['test:v3-hub-relay-runtime-closeout-red-fixtures', 'Hub Relay closeout mutations are rejected'],
  ['verify:v3-architecture-docs', 'V3 architecture docs umbrella'],
  ['verify:v3-hub-pipeline-core-manifests', 'V3 hub pipeline core manifests'],
  ['test:v3-hub-pipeline-core-manifest-red-fixtures', 'Hub pipeline manifest mutations are rejected'],
];

const failures = [];
const passedSteps = [];
for (const [script, description] of STEPS) {
  const r = spawnSync('npm', ['run', '--silent', script], { stdio: 'inherit', cwd: process.cwd() });
  const ok = r.status === 0;
  const banner = ok ? 'PASS' : 'FAIL';
  const diagnostic = ok
    ? ''
    : ` (exit=${r.status ?? 'null'}${r.signal ? `, signal=${r.signal}` : ''}${r.error ? `, error=${r.error.code ?? r.error.message}` : ''})`;
  process.stdout.write(`[verify:v3-architecture-ci] ${banner} ${script} - ${description}${diagnostic}\n`);
  if (!ok) {
    failures.push({ script });
  } else {
    passedSteps.push(script);
  }
}

if (failures.length > 0) {
  process.stdout.write(`\n[verify:v3-architecture-ci] FAILED at ${failures[0].script} (${failures.length} sub-failure total in run)\n`);
  process.stdout.write(`[verify:v3-architecture-ci] failed sub-gates: ${failures.map(({ script }) => script).join(', ')}\n`);
  process.stdout.write(`[verify:v3-architecture-ci] passed sub-gates: ${passedSteps.length}/${STEPS.length}\n`);
  process.exit(1);
}

process.stdout.write(`\n[verify:v3-architecture-ci] ok (${passedSteps.length}/${STEPS.length} sub-gates green)\n`);
