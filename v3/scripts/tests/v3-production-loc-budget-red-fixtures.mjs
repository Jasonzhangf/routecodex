#!/usr/bin/env node
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const scriptPath = join(repoRoot, 'v3/scripts/architecture/verify-v3-production-loc-budget.mjs');
const tempParent = process.env.RCC_TMP_ROOT
  ? resolve(process.env.RCC_TMP_ROOT)
  : join(repoRoot, 'build-control/temp');
mkdirSync(tempParent, { recursive: true });
const fixtureRoot = mkdtempSync(join(tempParent, 'v3-production-loc-budget-'));

function writeFixture({ source, total, target, redline, crates = { demo: { current: total, target } } }) {
  mkdirSync(join(fixtureRoot, 'v3/crates/demo/src'), { recursive: true });
  writeFileSync(join(fixtureRoot, 'v3/crates/demo/src/lib.rs'), source);
  mkdirSync(join(fixtureRoot, 'docs/architecture'), { recursive: true });
  writeFileSync(
    join(fixtureRoot, 'docs/architecture/v3-production-loc-budget.json'),
    JSON.stringify({ version: 1, total, target, redline_50pct: redline, crates }),
  );
}

function run(...args) {
  return spawnSync(process.execPath, [scriptPath, ...args], {
    encoding: 'utf8',
    env: { ...process.env, ROUTECODEX_V3_SOURCE_ROOT: fixtureRoot },
  });
}

const baselineSource = [
  'fn one() -> u8 { 1 }',
  'fn two() -> u8 { 2 }',
  '',
  'fn three() -> u8 { 3 }',
  '',
].join('\n');

try {
  // Excluded test paths and inline cfg(test) blocks must not affect production LOC.
  writeFixture({ source: baselineSource, total: 4, target: 2, redline: 3 });
  mkdirSync(join(fixtureRoot, 'v3/crates/demo/src/tests'), { recursive: true });
  writeFileSync(join(fixtureRoot, 'v3/crates/demo/src/tests/helper.rs'), 'fn test_helper() {}\n'.repeat(20));
  writeFileSync(join(fixtureRoot, 'v3/crates/demo/src/lib_tests.rs'), 'fn extra_test() {}\n'.repeat(20));
  writeFileSync(
    join(fixtureRoot, 'v3/crates/demo/src/standalone_probe.rs'),
    `#[test]\nfn standalone_probe() {\n${'    let _ = 1;\n'.repeat(20)}}\n#[tokio::test]\nasync fn standalone_async_probe() {\n${'    let _ = 2;\n'.repeat(20)}}\n`,
  );
  writeFileSync(
    join(fixtureRoot, 'v3/crates/demo/src/cfg_tests.rs'),
    `${baselineSource}\n#[cfg(test)]\nmod tests {\n${'    fn t() {}\n'.repeat(20)}}\n`,
  );
  assert.equal(run().status, 0, 'current baseline must pass');
  assert.equal(run('--json').status, 0, 'json mode must pass');

  // Growth in an existing crate must fail.
  writeFixture({ source: `${baselineSource}fn extra() -> u8 { 4 }\n`, total: 4, target: 2, redline: 3 });
  const grown = run();
  assert.notEqual(grown.status, 0, 'growth must fail');
  assert.match(grown.stderr, /demo: 5 production LOC > baseline 4 \(\+1\)/);
  assert.match(grown.stderr, /total production LOC 5 > baseline 4 \(\+1\)/);

  // A new unbudgeted crate must fail.
  writeFixture({ source: baselineSource, total: 4, target: 2, redline: 3 });
  mkdirSync(join(fixtureRoot, 'v3/crates/newcrate/src'), { recursive: true });
  writeFileSync(join(fixtureRoot, 'v3/crates/newcrate/src/lib.rs'), baselineSource);
  const unbudgeted = run();
  assert.notEqual(unbudgeted.status, 0, 'unbudgeted crate must fail');
  assert.match(unbudgeted.stderr, /new\/unbudgeted crate newcrate: 4 production LOC/);
  rmSync(join(fixtureRoot, 'v3/crates/newcrate'), { recursive: true, force: true });

  // Redline enforcement stays separate from the ratchet.
  const overRedline = run('--enforce-redline');
  assert.notEqual(overRedline.status, 0, 'LOC above redline must fail when redline is enforced');
  assert.match(overRedline.stderr, /total production LOC 4 > 50% redline 3 \(\+1\)/);

  // Reduction is allowed and reaches the redline when enforced.
  writeFixture({ source: 'fn one() -> u8 { 1 }\n', total: 4, target: 2, redline: 3 });
  const reduced = run('--enforce-redline');
  assert.equal(reduced.status, 0, 'reduction within redline must pass');
  assert.match(reduced.stdout, /net_prod_loc=-3/);
  assert.match(reduced.stdout, /reduced crates: demo -3/);
} finally {
  rmSync(fixtureRoot, { recursive: true, force: true });
}

process.stdout.write('[test:v3-production-loc-budget-red-fixtures] PASS\n');