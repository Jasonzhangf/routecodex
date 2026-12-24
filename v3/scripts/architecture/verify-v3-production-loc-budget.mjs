#!/usr/bin/env node
// V3 production Rust LOC ratchet and 50% ablation budget.
//
// The frozen baseline is intentionally measured with a stable, dependency-free
// methodology so every ablation batch reports the same LOC number:
// - Scan `v3/crates/**/*.rs`.
// - Exclude `target` / `tests` directories and test helper files
//   (`tests.rs`, any stem containing `tests`, `test_*.rs`, `*_test.rs`).
// - Exclude inline `#[cfg(test)]` items and test functions (`#[test]`,
//   `#[tokio::test]`), even when they are not wrapped in a test module.
// - Keep comments and blank lines; report non-empty lines as a secondary metric.
//
// This gate fails when current production LOC grows above the recorded baseline
// or a new crate appears without a budget entry. Reductions are allowed and are
// reported as progress toward the 50% redline. `--enforce-redline` additionally
// fails until total LOC is at or below the redline for the final ablation exit.

import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { basename, dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const defaultRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const root = process.env.ROUTECODEX_V3_SOURCE_ROOT
  ? resolve(process.env.ROUTECODEX_V3_SOURCE_ROOT)
  : defaultRoot;
const cratesRoot = resolve(root, 'v3/crates');
const baselinePath = resolve(root, 'docs/architecture/v3-production-loc-budget.json');
const args = new Set(process.argv.slice(2));
const jsonOutput = args.has('--json');
const enforceRedline = args.has('--enforce-redline');

function productionLines(source) {
  const lines = source.split('\n');
  if (source.endsWith('\n')) lines.pop();
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const trimmed = lines[i].trim();
    const isTestItem = trimmed.startsWith('#[cfg(test)]')
      || /^#\[(?:tokio::)?test\]/.test(trimmed);
    if (isTestItem) {
      let j = i + 1;
      while (j < lines.length && lines[j].trim().startsWith('#[')) j += 1;
      if (j < lines.length) {
        if (lines[j].includes(';') && !lines[j].includes('{')) {
          i = j + 1;
          continue;
        }
        let depth = 0;
        let started = false;
        let k = j;
        for (; k < lines.length; k += 1) {
          for (const character of lines[k]) {
            if (character === '{') {
              depth += 1;
              started = true;
            } else if (character === '}') {
              depth -= 1;
            }
          }
          if (started && depth <= 0) break;
        }
        i = k + 1;
        continue;
      }
    }
    out.push(lines[i]);
    i += 1;
  }
  return out;
}

function isExcludedPath(relativePath) {
  const segments = relativePath.split(sep);
  if (segments.includes('target') || segments.includes('tests')) return true;
  const file = segments[segments.length - 1];
  const stem = basename(file, '.rs');
  return file === 'tests.rs'
    || stem.includes('tests')
    || file.startsWith('test_')
    || file.endsWith('_test.rs');
}

function collectProductionFiles(directory, out = []) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === 'target' || entry.name === 'tests') continue;
      collectProductionFiles(path, out);
    } else if (entry.isFile() && entry.name.endsWith('.rs')) {
      const relativePath = relative(cratesRoot, path);
      if (!isExcludedPath(relativePath)) out.push(path);
    }
  }
  return out;
}

function measure() {
  const files = collectProductionFiles(cratesRoot);
  const crates = {};
  let total = 0;
  let nonemptyTotal = 0;
  for (const file of files.sort()) {
    const relativePath = relative(cratesRoot, file);
    const crate = relativePath.split(sep)[0];
    const lines = productionLines(readFileSync(file, 'utf8'));
    const nonempty = lines.filter((line) => line.trim().length > 0).length;
    if (!crates[crate]) crates[crate] = { loc: 0, nonempty: 0, files: 0 };
    crates[crate].loc += lines.length;
    crates[crate].nonempty += nonempty;
    crates[crate].files += 1;
    total += lines.length;
    nonemptyTotal += nonempty;
  }
  return { total, nonempty_total: nonemptyTotal, crates };
}

function fail(message) {
  failures.push(message);
}

const failures = [];

if (!existsSync(cratesRoot)) {
  console.error(`[verify:v3-production-loc-budget] missing crate root: ${cratesRoot}`);
  process.exit(1);
}
if (!existsSync(baselinePath)) {
  console.error(`[verify:v3-production-loc-budget] missing baseline: ${baselinePath}`);
  process.exit(1);
}

let baseline;
try {
  baseline = JSON.parse(readFileSync(baselinePath, 'utf8'));
} catch (error) {
  console.error(`[verify:v3-production-loc-budget] invalid baseline JSON: ${error.message}`);
  process.exit(1);
}
if (baseline.version !== 1 || typeof baseline.total !== 'number' || typeof baseline.crates !== 'object') {
  console.error('[verify:v3-production-loc-budget] baseline must declare version=1, total, and crates');
  process.exit(1);
}

const current = measure();
const budgetCrates = baseline.crates;
const baselineTotal = baseline.total;
const redline = baseline.redline_50pct;
const target = baseline.target;

for (const [crate, value] of Object.entries(current.crates)) {
  const budget = budgetCrates[crate];
  if (!budget || typeof budget.current !== 'number') {
    fail(`new/unbudgeted crate ${crate}: ${value.loc} production LOC`);
    continue;
  }
  if (value.loc > budget.current) {
    fail(`${crate}: ${value.loc} production LOC > baseline ${budget.current} (+${value.loc - budget.current})`);
  }
}
if (current.total > baselineTotal) {
  fail(`total production LOC ${current.total} > baseline ${baselineTotal} (+${current.total - baselineTotal})`);
}
if (typeof redline !== 'number' || typeof target !== 'number') {
  fail('baseline must declare numeric redline_50pct and target');
} else if (enforceRedline && current.total > redline) {
  fail(`total production LOC ${current.total} > 50% redline ${redline} (+${current.total - redline})`);
}

if (failures.length > 0) {
  console.error(`[verify:v3-production-loc-budget] failed (${failures.length})`);
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

const net = current.total - baselineTotal;
const reductions = Object.entries(current.crates)
  .filter(([crate]) => budgetCrates[crate] && current.crates[crate].loc < budgetCrates[crate].current)
  .map(([crate, value]) => ({ crate, delta: value.loc - budgetCrates[crate].current }))
  .sort((left, right) => left.delta - right.delta);

const summary = {
  total: current.total,
  nonempty_total: current.nonempty_total,
  baseline_total: baselineTotal,
  net_prod_loc: net,
  redline_50pct: redline,
  target,
  gap_to_redline: current.total - redline,
  gap_to_target: current.total - target,
  reductions,
  crates: current.crates,
};

if (jsonOutput) {
  process.stdout.write(`${JSON.stringify(summary, null, 2)}\n`);
} else {
  console.log(
    `[verify:v3-production-loc-budget] ok total=${summary.total}; nonempty=${summary.nonempty_total}; `
      + `baseline=${summary.baseline_total}; net_prod_loc=${summary.net_prod_loc >= 0 ? '+' : ''}${summary.net_prod_loc}; `
      + `redline=${summary.redline_50pct}; target=${summary.target}; `
      + `gap_to_redline=${summary.gap_to_redline}; gap_to_target=${summary.gap_to_target}`,
  );
  if (reductions.length > 0) {
    console.log(
      `[verify:v3-production-loc-budget] reduced crates: `
        + reductions.map(({ crate, delta }) => `${crate} ${delta}`).join(', '),
    );
  }
}