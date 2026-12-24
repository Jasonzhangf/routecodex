#!/usr/bin/env node
// Fixed hot-path benchmark runner for the 100x proxy-own-cost target.
//
// Usage:
//   node v3/scripts/bench/run-hotpath-bench.mjs
//   node v3/scripts/bench/run-hotpath-bench.mjs --write-baseline
//   node v3/scripts/bench/run-hotpath-bench.mjs --no-compare
//
// The benchmark must be built with Cargo's release profile so comparisons are
// meaningful. The default comparison fails when any measured scenario regresses
// by more than 5% in proxy-own CPU time.

import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const baselinePath = resolve(root, 'docs/benchmarks/v3-hotpath-baseline.json');
const args = new Set(process.argv.slice(2));
const writeBaseline = args.has('--write-baseline');
const noCompare = args.has('--no-compare');
const MARKER = 'RCC_HOTPATH_BENCH ';

function runBenchmark() {
  const result = spawnSync(
    'cargo',
    [
      'test',
      '--manifest-path',
      'v3/Cargo.toml',
      '-p',
      'routecodex-v3-runtime',
      '--test',
      'hotpath_perf_fixture',
      '--release',
      '--',
      '--ignored',
      '--nocapture',
      '--test-threads=1',
    ],
    {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE ?? 'true' },
      maxBuffer: 16 * 1024 * 1024,
    },
  );
  if (result.status !== 0) {
    process.stderr.write(result.stdout ?? '');
    process.stderr.write(result.stderr ?? '');
    throw new Error(`hotpath benchmark failed with exit ${result.status}`);
  }
  const scenarios = {};
  for (const line of `${result.stdout ?? ''}\n${result.stderr ?? ''}`.split('\n')) {
    const start = line.indexOf(MARKER);
    if (start < 0) continue;
    try {
      const sample = JSON.parse(line.slice(start + MARKER.length));
      if (typeof sample.scenario !== 'string') continue;
      scenarios[sample.scenario] = sample;
    } catch {
      // Ignore diagnostic lines that merely include the marker text.
    }
  }
  if (Object.keys(scenarios).length === 0) {
    process.stderr.write(result.stdout ?? '');
    process.stderr.write(result.stderr ?? '');
    throw new Error('hotpath benchmark produced no RCC_HOTPATH_BENCH samples');
  }
  return scenarios;
}

function gitHead() {
  const result = spawnSync('git', ['rev-parse', '--short', 'HEAD'], {
    cwd: root,
    encoding: 'utf8',
  });
  return result.status === 0 ? result.stdout.trim() : 'unknown';
}

function fmt(value, digits = 2) {
  return Number(value).toFixed(digits);
}

const scenarios = runBenchmark();

if (writeBaseline) {
  mkdirSync(dirname(baselinePath), { recursive: true });
  writeFileSync(
    baselinePath,
    `${JSON.stringify(
      {
        version: 1,
        baseline_commit: gitHead(),
        profile: 'release',
        methodology:
          'Fixed hotpath_perf_fixture scenarios; proxy-own CPU ns, allocation count/bytes, p50/p99. Compare current release run to this baseline.',
        scenarios,
      },
      null,
      2,
    )}\n`,
  );
  console.log(`[hotpath-bench] wrote baseline ${baselinePath}`);
}

let baseline = null;
if (!noCompare && existsSync(baselinePath)) {
  baseline = JSON.parse(readFileSync(baselinePath, 'utf8'));
  if (baseline.version !== 1 || !baseline.scenarios) {
    throw new Error(`invalid hotpath baseline: ${baselinePath}`);
  }
}

const failures = [];
for (const [name, sample] of Object.entries(scenarios).sort(([left], [right]) => left.localeCompare(right))) {
  const base = baseline?.scenarios?.[name];
  if (base) {
    const cpuRatio = sample.cpu_ns_per_iter / base.cpu_ns_per_iter;
    const allocRatio = sample.alloc_count_per_iter / Math.max(base.alloc_count_per_iter, 1);
    console.log(
      `[hotpath-bench] ${name}: cpu=${fmt(sample.cpu_ns_per_iter, 0)}ns (${fmt(cpuRatio, 3)}x baseline), `
        + `alloc=${fmt(sample.alloc_count_per_iter, 1)} (${fmt(allocRatio, 3)}x), `
        + `alloc_bytes=${fmt(sample.alloc_bytes_per_iter, 0)}, p50=${fmt(sample.p50_ns, 0)}ns, p99=${fmt(sample.p99_ns, 0)}ns`,
    );
    if (cpuRatio > 1.05) {
      failures.push(`${name}: CPU regression ${fmt((cpuRatio - 1) * 100, 1)}% exceeds 5% gate`);
    }
  } else {
    console.log(
      `[hotpath-bench] ${name}: cpu=${fmt(sample.cpu_ns_per_iter, 0)}ns, `
        + `alloc=${fmt(sample.alloc_count_per_iter, 1)}, alloc_bytes=${fmt(sample.alloc_bytes_per_iter, 0)}`,
    );
  }
}

if (baseline) {
  for (const name of Object.keys(baseline.scenarios)) {
    if (!scenarios[name]) failures.push(`${name}: missing from current benchmark output`);
  }
}

if (failures.length > 0) {
  console.error(`[hotpath-bench] failed (${failures.length})`);
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

if (baseline) {
  console.log('[hotpath-bench] PASS (no scenario regressed more than 5% in CPU time)');
} else if (!writeBaseline) {
  console.log('[hotpath-bench] done (no baseline file; run with --write-baseline to freeze one)');
}