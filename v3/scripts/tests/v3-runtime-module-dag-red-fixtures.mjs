#!/usr/bin/env node
// Red fixture for verify-v3-runtime-module-dag.mjs.
// Each case stages a minimal runtime source tree and dependency baseline in a
// temporary root, then runs the real verifier with ROUTECODEX_V3_SOURCE_ROOT.

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const verifier = resolve(
  dirname(fileURLToPath(import.meta.url)),
  '../architecture/verify-v3-runtime-module-dag.mjs',
);

function stage(files, edges) {
  const root = mkdtempSync(join(tmpdir(), 'rcc-runtime-module-dag-'));
  const src = join(root, 'v3/crates/routecodex-v3-runtime/src');
  mkdirSync(src, { recursive: true });
  for (const [relativePath, content] of Object.entries(files)) {
    const absolute = join(src, relativePath);
    mkdirSync(dirname(absolute), { recursive: true });
    writeFileSync(absolute, content);
  }
  const architecture = join(root, 'docs/architecture');
  mkdirSync(architecture, { recursive: true });
  writeFileSync(
    join(architecture, 'v3-runtime-module-dependency-baseline.json'),
    JSON.stringify({
      version: 1,
      source_root: 'v3/crates/routecodex-v3-runtime/src',
      edges,
    }, null, 2),
  );
  return root;
}

function runCase(name, files, edges, expectedStatus, expectedText) {
  const root = stage(files, edges);
  try {
    const result = spawnSync(process.execPath, [verifier], {
      encoding: 'utf8',
      env: { ...process.env, ROUTECODEX_V3_SOURCE_ROOT: root },
    });
    const output = `${result.stdout}\n${result.stderr}`;
    if (result.status !== expectedStatus) {
      throw new Error(`${name}: expected exit ${expectedStatus}, got ${result.status}\n${output}`);
    }
    if (expectedText && !output.includes(expectedText)) {
      throw new Error(`${name}: output missing ${JSON.stringify(expectedText)}\n${output}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const greenFiles = {
  'lib.rs': 'pub mod hub_v1;\npub mod kernel;\n',
  'hub_v1.rs': 'pub fn bridge() { crate::kernel::run(); }\n',
  'kernel.rs': 'pub fn run() { crate::hub_v1::bridge(); }\n',
};
const greenEdges = {
  'hub_v1->kernel': 1,
  'kernel->hub_v1': 1,
};

runCase('green baseline', greenFiles, greenEdges, 0, 'ok');

runCase('new edge is rejected', {
  ...greenFiles,
  'operation_runner/entry.rs': 'pub fn entry() { crate::hub_v1::bridge(); }\n',
}, greenEdges, 1, 'new runtime top-level module edge operation_runner->hub_v1');

runCase('edge file-count growth is rejected', {
  ...greenFiles,
  'hub_v1/extra.rs': 'pub fn extra() { crate::kernel::run(); }\n',
}, greenEdges, 1, 'runtime top-level module edge grew hub_v1->kernel');

runCase('comments and literals do not create edges', {
  ...greenFiles,
  'operation_runner/noise.rs': [
    '// crate::hub_v1::bridge();',
    '/* crate::kernel::run(); */',
    'pub fn noise() -> &\'static str { "crate::hub_v1" }',
    'pub fn raw() -> &\'static str { r#"crate::kernel"# }',
  ].join('\n'),
}, greenEdges, 0, 'ok');

runCase('root re-export cannot conceal kernel ownership', {
  ...greenFiles,
  'lib.rs': 'pub mod hub_v1; pub mod kernel; pub use kernel::{Carrier, transport};',
  'kernel.rs': 'pub struct Carrier; pub fn transport() {}',
  'hub_v1.rs': 'pub fn run(_: crate::Carrier) { crate::transport(); }',
}, {}, 1, 'hub_v1->kernel via crate::Carrier');

runCase('root re-export resolves to its defining module', {
  'lib.rs': 'pub mod shared_parts; pub mod protocol_contract; pub use protocol_contract::Helper;',
  'shared_parts.rs': 'pub fn run(_: crate::Helper) {}',
  'protocol_contract.rs': 'pub struct Helper;',
}, {}, 1, 'new runtime top-level module edge shared_parts->protocol_contract');

console.log('[test:v3-runtime-module-dag-red-fixtures] ok (6 cases)');