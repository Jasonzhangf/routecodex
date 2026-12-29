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
    name: 'Provider health contract loses the single disposition table marker',
    file: 'docs/agent-routing/15-transparent-proxy-contract.md',
    from: 'V3_PROVIDER_FAILURE_DISPOSITION_TABLE',
    to: 'LEGACY_HEALTH_DISPOSITION_TABLE',
  },
  {
    name: 'Provider health contract regresses to retired stage policy',
    file: 'docs/agent-routing/15-transparent-proxy-contract.md',
    from: 'There is no parallel score, EWMA, stage, correlation, independent session/auth-key/global cooldown, or probe ladder.',
    to: 'Provider-level Stage 1 is restored for 3 distinct keys.',
  },
  {
    name: 'Precool contract references stale requirement version v9 instead of active v10',
    file: 'docs/agent-routing/15-transparent-proxy-contract.md',
    from: 'routecodex-precool-observation-and-healthy-alternative` v10',
    to: 'routecodex-precool-observation-and-healthy-alternative` v9',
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