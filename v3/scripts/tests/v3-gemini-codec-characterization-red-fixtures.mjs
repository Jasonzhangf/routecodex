#!/usr/bin/env node
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const cwd = process.cwd();
const repoRoot = existsSync(resolve(cwd, 'v3/crates'))
  ? cwd
  : existsSync(resolve(cwd, 'crates'))
    ? resolve(cwd, '..')
    : cwd;
const verifier = resolve(repoRoot, 'v3/scripts/architecture/verify-v3-gemini-codec-characterization.mjs');
const source = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs';
const tests = 'v3/crates/routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs';
const copied = [
  source,
  tests,
  'v3/crates/routecodex-v3-server/src',
  'v3/crates/routecodex-v3-provider-responses/src',
  'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/resource_hooks.rs',
  'v3/crates/routecodex-v3-runtime/src/kernel.rs',
  'docs/architecture/v3-function-map.yml',
  'docs/architecture/v3-verification-map.yml',
  'docs/architecture/v3-mainline-call-map.yml',
  'package.json',
];
function copyPath(root, relative) {
  const target = resolve(root, relative);
  mkdirSync(dirname(target), { recursive: true });
  cpSync(resolve(repoRoot, relative), target, { recursive: true });
}
const fixtures = [
  ['hook registration', source, 'use super::{', 'use super::{ compile_v3_hub_v1_static_registry,', /forbidden.*compile_v3_hub_v1_static_registry/],
  ['protocol branch', source, 'V3HubEntryProtocol::Gemini', 'V3HubEntryProtocol::Responses', /missing V3HubEntryProtocol::Gemini|forbidden.*Responses/],
  ['business-name guard revival', source, 'use serde_json::{Map, Value};', 'fn reject_side_channel_fields() {}\nuse serde_json::{Map, Value};', /forbidden.*reject_side_channel_fields/],
  ['function response identity governance revival', source, 'pub fn validate_v3_gemini_client_input_payload(', 'fn validate_function_response_identity(functionResponse: &Value) { let _ = functionResponse; }\npub fn validate_v3_gemini_client_input_payload(', /forbidden.*functionResponse|forbidden.*InvalidFunctionResponseIdentity/],
  ['response validation coverage removed', tests, 'gemini_response_validation_preserves_filter_terminal_rules', 'gemini_response_validation_removed', /missing gemini_response_validation_preserves_filter_terminal_rules/],
];
const failures = [];
for (const [name, relative, from, to, diagnostic] of fixtures) {
  const root = mkdtempSync(join(tmpdir(), 'routecodex-v3-gemini-codec-red-'));
  try {
    for (const path of copied) copyPath(root, path);
    const target = join(root, relative);
    const original = readFileSync(target, 'utf8');
    if (!original.includes(from)) throw new Error(`${name}: fixture source missing`);
    writeFileSync(target, original.split(from).join(to));
    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
    const output = `${result.stdout ?? ''}\n${result.stderr ?? ''}`;
    if (result.status === 0) failures.push(`${name}: gate unexpectedly passed`);
    else if (!diagnostic.test(output)) failures.push(`${name}: wrong diagnostic: ${output.slice(-600)}`);
  } finally { rmSync(root, { recursive: true, force: true }); }
}
if (failures.length) {
  console.error('[test:v3-gemini-codec-characterization-red-fixtures] failed');
  failures.forEach(failure => console.error(`- ${failure}`));
  process.exit(1);
}
console.log(`[test:v3-gemini-codec-characterization-red-fixtures] ok (${fixtures.length} forbidden mutations rejected)`);