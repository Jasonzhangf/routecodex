#!/usr/bin/env node
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const repoRoot = process.cwd();
const verifier = resolve(repoRoot, 'scripts/architecture/verify-agent-contract-drift.mjs');
const tempParent = resolve(repoRoot, '.appsdk-control');
mkdirSync(tempParent, { recursive: true });

const cases = [
  {
    name: 'Provider health removal contract references stale requirement version',
    file: 'docs/agent-routing/15-transparent-proxy-contract.md',
    from: 'routecodex-provider-health-subsystem-removed` v1',
    to: 'routecodex-provider-health-subsystem-removed` v0',
  },
  {
    name: 'Provider health contract drops the removed-subsystem clause',
    file: 'docs/agent-routing/15-transparent-proxy-contract.md',
    from: 'There is no cross-request provider health subsystem',
    to: 'There is a cross-request provider health cache',
  },
  {
    name: 'Provider health contract regresses to a removed disposition table',
    file: 'docs/agent-routing/15-transparent-proxy-contract.md',
    from: '- Provider: wire construction, auth, and transport.',
    to: '- Provider: wire construction, auth, transport, and V3_PROVIDER_FAILURE_DISPOSITION_TABLE.',
  },
];

const failures = [];
for (const testCase of cases) {
  const root = mkdtempSync(join(tempParent, 'agent-contract-drift-'));
  try {
    for (const source of ['AGENTS.md', 'docs/README.md', 'docs/agent-routing', '.appsdk']) {
      const target = resolve(root, source);
      mkdirSync(resolve(target, '..'), { recursive: true });
      cpSync(resolve(repoRoot, source), target, { recursive: true });
    }

    const target = resolve(root, testCase.file);
    if (!existsSync(target)) throw new Error(`${testCase.name}: fixture file missing`);
    const source = readFileSync(target, 'utf8');
    if (!source.includes(testCase.from)) throw new Error(`${testCase.name}: mutation source missing`);
    writeFileSync(target, source.replace(testCase.from, testCase.to));

    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
    if (result.status === 0) {
      failures.push(`${testCase.name}: verifier unexpectedly passed`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

if (failures.length > 0) {
  console.error('[test:agent-contract-drift-red-fixtures] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log(`[test:agent-contract-drift-red-fixtures] ok (${cases.length} mutations rejected)`);