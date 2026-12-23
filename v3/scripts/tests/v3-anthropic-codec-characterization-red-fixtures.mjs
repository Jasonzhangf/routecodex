#!/usr/bin/env node
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative as relativePath, resolve, sep } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const verifier = resolve(repoRoot, 'v3/scripts/architecture/verify-v3-anthropic-codec-characterization.mjs');
const codec = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs';
const toolProjection = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec_tool_projection.rs';
const responsesToAnthropic = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec/responses_to_anthropic.rs';
const tests = 'v3/crates/routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs';
const fixtures = [
  ['hook registration', codec, 'use super::{', 'use super::{ compile_v3_hub_v1_static_registry,', /forbidden.*compile_v3_hub_v1_static_registry/],
  ['Gemini branch', codec, 'V3HubEntryProtocol::Anthropic', 'V3HubEntryProtocol::Gemini', /missing V3HubEntryProtocol::Anthropic|forbidden.*Gemini/],
  ['business-name guard revival', codec, 'use super::{', 'fn reject_side_channel_fields() {}\nuse super::{', /forbidden.*reject_side_channel_fields/],
  ['provider error guard removed', codec, 'MalformedProviderError', 'MalformedProviderFailure', /missing MalformedProviderError/],
  ['SSE validator bypassed', codec, 'V3HubTransportIntent::Sse => validate_sse_event(payload)', 'V3HubTransportIntent::Sse => Ok(())', /missing V3HubTransportIntent::Sse => validate_sse_event\(payload\)/],
  ['request validator removed', codec, 'validate_v3_anthropic_client_input_payload', 'validate_v3_anthropic_client_input_removed', /missing validate_v3_anthropic_client_input_payload/],
  ['native search declaration passthrough removed', toolProjection, 'strip_prefix("web_search_")', 'strip_prefix("unknown_tool_")', /missing strip_prefix\("web_search_"\)/],
  ['Responses search declaration omission removed', responsesToAnthropic, 'web_search_preview', 'search_preview_removed', /missing web_search_preview/],
  ['retired search tool synthesis revived', responsesToAnthropic, 'use super::*;', 'fn responses_web_search_tool_as_anthropic_tool() {}\nuse super::*;', /forbidden.*responses_web_search_tool_as_anthropic_tool/],
  ['request validation required test removed', tests, 'anthropic_request_validation_preserves_messages_and_tools', 'anthropic_request_validation_removed', /missing anthropic_request_validation_preserves_messages_and_tools/],
  ['npm script points to missing file', 'package.json', [
    'node v3/scripts/run-v3-cargo-test.mjs +stable -p routecodex-v3-runtime --test hub_anthropic_codec_characterization',
    'node scripts/run-v3-cargo-test.mjs -p routecodex-v3-runtime --test hub_anthropic_codec_characterization',
  ], 'node missing/run-v3-cargo-test.mjs -p routecodex-v3-runtime --test hub_anthropic_codec_characterization', /test:v3-anthropic-codec-characterization references missing script missing\/run-v3-cargo-test\.mjs/],
];

const failures = [];
for (const [index, [name, relative, from, to, diagnostic]] of fixtures.entries()) {
  const root = mkdtempSync(join(tmpdir(), 'routecodex-v3-anthropic-codec-red-'));
  try {
    for (const entry of ['v3', 'docs', 'scripts', 'package.json']) {
      const sourceRoot = resolve(repoRoot, entry);
      cpSync(sourceRoot, join(root, entry), {
        recursive: true,
        dereference: entry === 'scripts',
        filter: (source) => !relativePath(sourceRoot, source).split(sep).some((part) => part === 'target' || part === 'build-control'),
      });
    }
    if (index === 0) {
      const baseline = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
      if (baseline.status !== 0) {
        throw new Error('unmutated fixture must pass: ' + (baseline.stdout ?? '') + (baseline.stderr ?? ''));
      }
    }
    const target = join(root, relative);
    const source = readFileSync(target, 'utf8');
    const fixtureSource = (Array.isArray(from) ? from : [from]).find((candidate) => source.includes(candidate));
    if (!fixtureSource) throw new Error(name + ': fixture source missing');
    writeFileSync(target, source.split(fixtureSource).join(to));
    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
    const output = (result.stdout ?? '') + '\n' + (result.stderr ?? '');
    if (result.status === 0) failures.push(name + ': gate unexpectedly passed');
    else if (!diagnostic.test(output)) failures.push(name + ': wrong diagnostic: ' + output.slice(-600));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
if (failures.length) {
  console.error('[test:v3-anthropic-codec-characterization-red-fixtures] failed');
  for (const failure of failures) console.error('- ' + failure);
  process.exit(1);
}
console.log('[test:v3-anthropic-codec-characterization-red-fixtures] ok (' + fixtures.length + ' forbidden mutations rejected)');