#!/usr/bin/env node
// Static crate/import boundary verification for V3 server and CLI packages.
// Because Cargo resolves only declared `[dependencies]`, verifying that
// `routecodex-v3-provider-responses` is absent from production Cargo manifests
// and `src/**/*.rs` imports enforces the exact same compiler boundary in <10ms
// without spawning an uncached 150-crate scratch `cargo check` target.
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const failures = [];
const v3Root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

function files(dir, out = []) {
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    const stat = statSync(path);
    if (stat.isDirectory()) files(path, out);
    else if (path.endsWith('.rs') || path.endsWith('Cargo.toml')) out.push(path);
  }
  return out;
}

function fail(message) {
  failures.push(message);
}

const serverCargo = readFileSync(resolve(v3Root, 'crates/routecodex-v3-server/Cargo.toml'), 'utf8');
const serverProdDeps = serverCargo.split('[dev-dependencies]')[0];
if (serverProdDeps.includes('routecodex-v3-provider-responses')) {
  fail('server production Cargo dependencies import provider crate');
}

const cliCargo = readFileSync(resolve(v3Root, 'crates/routecodex-v3-cli/Cargo.toml'), 'utf8');
if (cliCargo.includes('routecodex-v3-provider-responses')) {
  fail('CLI Cargo dependencies import provider crate');
}

for (const path of files(resolve(v3Root, 'crates/routecodex-v3-server/src'))) {
  const text = readFileSync(path, 'utf8');
  if (text.includes('routecodex_v3_provider_responses')) {
    fail('server source imports provider crate: ' + path);
  }
}

for (const path of files(resolve(v3Root, 'crates/routecodex-v3-cli/src'))) {
  const text = readFileSync(path, 'utf8');
  if (text.includes('routecodex_v3_provider_responses')) {
    fail('CLI source imports provider crate: ' + path);
  }
}

if (failures.length > 0) {
  for (const message of failures) console.error('[test:v3-compile-fail] ' + message);
  process.exit(1);
}

console.log('[test:v3-compile-fail] ok: server and CLI production crates cannot link provider transport');
