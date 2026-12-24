#!/usr/bin/env node
import { runAll, v3Root } from './_common.mjs';
import { resolve } from 'node:path';

const entries = [
  {
    label: 'independent-build-isolation-red-fixtures',
    command: 'node',
    args: ['tests/scripts/v3-independent-build-isolation-red-fixtures.mjs'],
    severity: 'BLOCK',
  },
  {
    label: 'aggregate-environment-availability-regression',
    command: 'node',
    args: ['scripts/tests/v3-aggregate-environment-availability-regression.mjs'],
    severity: 'BLOCK',
  },
  {
    label: 'build-test-artifact-budget-red-fixtures',
    command: 'node',
    args: ['tests/scripts/v3-build-test-artifact-budget-red-fixtures.mjs'],
    severity: 'BLOCK',
  },
  {
    label: 'test:v3-hub-skeleton-doc-red-fixtures',
    command: 'npm',
    args: ['run', '--silent', 'test:v3-hub-skeleton-doc-red-fixtures'],
    cwd: resolve(v3Root, '..'),
    tempDir: false,
    severity: 'BLOCK',
  },
  ...[
    'scripts/tests/v3-chip-netlist-red-fixtures.mjs',
    'scripts/tests/v3-mainline-caller-flow-red-fixtures.mjs',
    'scripts/tests/v3-production-loc-budget-red-fixtures.mjs',
    'scripts/tests/v3-resource-relation-edge-lock-red-fixtures.mjs',
    'scripts/tests/v3-runtime-module-dag-red-fixtures.mjs',
    'scripts/tests/v3-source-gate-red-fixtures.mjs',
    'scripts/tests/v3-stage-protocol-shapes-red-fixtures.mjs',
  ].map((fixture) => ({
    label: fixture,
    command: 'node',
    args: [resolve(v3Root, fixture)],
    cwd: resolve(v3Root, '..'),
    tempDir: false,
    severity: 'BLOCK',
  })),
];

const { failures, warnings } = await runAll(entries);
if (warnings.length > 0) {
  process.stderr.write(`[v3 verify:red] WARN ${warnings.length} gate(s)\n`);
  for (const warning of warnings) process.stderr.write(`- ${warning}\n`);
}
if (failures.length > 0) {
  process.stderr.write(`[v3 verify:red] FAIL ${failures.length} gate(s)\n`);
  for (const failure of failures) process.stderr.write(`- ${failure}\n`);
  process.exitCode = 1;
} else {
  process.stdout.write('[v3 verify:red] PASS\n');
}
