#!/usr/bin/env node
// Behavioral regression for bug 8211850: the managed V3 Cargo test harness
// must hand the Cargo child an 8 MiB libtest stack default and must keep an
// explicit caller value untouched. The test runs the real wrapper executable
// and reads the environment that reaches a stubbed cargo child.
import assert from 'node:assert/strict';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const DEFAULT_V3_TEST_THREAD_STACK_BYTES = '8388608';
const v3Root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const wrapperPath = join(v3Root, 'scripts', 'run-v3-cargo-test.mjs');
const fixtureTargetDir = join(v3Root, 'target', 'stack-env-regression');
const fixtureRoot = mkdtempSync(join(tmpdir(), 'routecodex-v3-stack-env-'));
const fixtureBin = join(fixtureRoot, 'bin');
const childEnvLogPath = join(fixtureRoot, 'cargo-child-env.jsonl');
// Cargo announces binaries on stderr while libtest reports their results on stdout.
const evidenceWrites = [
  [2, '     Running tests/routing_table_contract.rs (target/debug/deps/routing_table_contract-123abc)'],
  [1, 'running 1 test'],
  [1, 'test route_priority_keeps_all_matching_reasons ... ok'],
  [1, 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'],
  [2, '     Running unittests src/lib.rs (target/debug/deps/routecodex_v3_runtime-456def)'],
  [1, 'running 1 test'],
  [1, 'test attempt_recovery::tests::ingress_flight_record_is_shared ... ok'],
  [1, 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s'],
];

function writeExecutable(path, body) {
  writeFileSync(path, body);
  chmodSync(path, 0o755);
}

function stubCargo() {
  // The fixture may be created under v3/ when TMPDIR points at build-control/temp,
  // where the nearest package.json is v3's "type": "module". Pin the stub's own
  // module type so the extensionless cargo shim always runs as CommonJS.
  writeFileSync(join(fixtureBin, 'package.json'), '{"type":"commonjs"}\n');
  writeExecutable(join(fixtureBin, 'cargo'), `#!/usr/bin/env node
const fs = require('node:fs');
fs.appendFileSync(${JSON.stringify(childEnvLogPath)}, JSON.stringify({
  args: process.argv.slice(2),
  rustMinStack: process.env.RUST_MIN_STACK === undefined ? null : process.env.RUST_MIN_STACK,
}) + '\\n');
if (process.env.ROUTECODEX_CARGO_TEST_EVIDENCE === '1') {
  for (const [fd, line] of ${JSON.stringify(evidenceWrites)}) fs.writeSync(fd, line + '\\n');
}
`);
}

function readCargoChildEnvironments() {
  if (!existsSync(childEnvLogPath)) return [];
  return readFileSync(childEnvLogPath, 'utf8')
    .trim()
    .split('\n')
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

function runWrapper({ rustMinStack, evidence = false } = {}) {
  if (existsSync(childEnvLogPath)) rmSync(childEnvLogPath);
  const env = {
    ...process.env,
    PATH: `${fixtureBin}${process.platform === 'win32' ? ';' : ':'}${process.env.PATH}`,
    CARGO_TARGET_DIR: fixtureTargetDir,
    ROUTECODEX_CARGO_TEST_EVIDENCE: evidence ? '1' : '0',
  };
  if (rustMinStack === undefined) delete env.RUST_MIN_STACK;
  else env.RUST_MIN_STACK = rustMinStack;
  const result = spawnSync(
    process.execPath,
    [wrapperPath, '--workspace', '--', '--nocapture'],
    { encoding: 'utf8', timeout: 120000, env },
  );
  return {
    status: result.status,
    signal: result.signal,
    stdout: result.stdout ?? '',
    stderr: result.stderr ?? '',
    error: result.error,
    cargoChildren: readCargoChildEnvironments(),
  };
}

try {
  mkdirSync(fixtureBin, { recursive: true });
  stubCargo();

  const unsetResult = runWrapper();
  assert.equal(
    unsetResult.status,
    0,
    `default-stack-run: wrapper must succeed (stderr: ${unsetResult.stderr}, error: ${unsetResult.error})`,
  );
  assert.equal(unsetResult.cargoChildren.length, 1, 'default-stack-run: exactly one Cargo child must run');
  assert.ok(unsetResult.cargoChildren[0].args.includes('test'), 'default-stack-run: the child must be a Cargo test run');
  assert.equal(
    unsetResult.cargoChildren[0].rustMinStack,
    DEFAULT_V3_TEST_THREAD_STACK_BYTES,
    'default-stack-run: an unset RUST_MIN_STACK must reach the Cargo child as exactly 8388608',
  );

  const explicitResult = runWrapper({ rustMinStack: '1048576' });
  assert.equal(
    explicitResult.status,
    0,
    `explicit-stack-run: wrapper must succeed (stderr: ${explicitResult.stderr}, error: ${explicitResult.error})`,
  );
  assert.equal(explicitResult.cargoChildren.length, 1, 'explicit-stack-run: exactly one Cargo child must run');
  assert.equal(
    explicitResult.cargoChildren[0].rustMinStack,
    '1048576',
    'explicit-stack-run: an explicit RUST_MIN_STACK must win over the harness default',
  );

  if (process.platform !== 'win32') {
    const ordered = runWrapper({ evidence: true });
    assert.equal(ordered.status, 0, `evidence-run: ${ordered.error ?? ordered.stderr}`);
    assert.equal(ordered.cargoChildren.length, 1, 'evidence-run: exactly one Cargo child must run');
    assert.deepEqual(
      ordered.stdout.split('\n').filter((line) => /^(?:\s*Running |running |test )/u.test(line)),
      evidenceWrites.map(([, line]) => line),
      'evidence-run: both Running headers must precede their own tests and summaries in one stream',
    );
    assert.doesNotMatch(ordered.stderr, /Running /u, 'evidence-run: do not duplicate headers on stderr');
  }
} finally {
  rmSync(fixtureRoot, { recursive: true, force: true });
  rmSync(fixtureTargetDir, { recursive: true, force: true });
}

process.stdout.write('[test:v3-cargo-test-stack-env-regression] PASS\n');
