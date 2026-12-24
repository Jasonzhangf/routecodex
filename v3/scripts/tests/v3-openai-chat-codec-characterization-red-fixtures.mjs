#!/usr/bin/env node
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const repoRoot = process.cwd();
const verifier = resolve(repoRoot, 'v3/scripts/architecture/verify-v3-openai-chat-codec-characterization.mjs');
const source = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs';
const tests = 'v3/crates/routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs';
const fixtures = [
  ['hook registration', source, 'use super::{', 'use super::{ compile_v3_hub_v1_static_registry,', /forbidden.*compile_v3_hub_v1_static_registry/],
  ['protocol branch', source, 'V3HubEntryProtocol::OpenAiChat', 'V3HubEntryProtocol::Responses', /missing V3HubEntryProtocol::OpenAiChat|forbidden.*Responses/],
  ['business-name guard revival', source, 'use crate::protocol_tables::{', 'fn reject_side_channel_fields() {}\nuse crate::protocol_tables::{', /forbidden.*reject_side_channel_fields/],
  ['tool identity governance revival', source, 'pub fn validate_v3_openai_chat_client_input_payload(', 'fn validate_message_tool_identity() {}\npub fn validate_v3_openai_chat_client_input_payload(', /forbidden.*validate_message_tool_identity/],
  ['request validation coverage removed', tests, 'openai_chat_request_validation_accepts_messages', 'openai_chat_request_validation_removed', /missing openai_chat_request_validation_accepts_messages/],
];
const failures = [];
for (const [name, relative, from, to, diagnostic] of fixtures) {
  const root = mkdtempSync(join(tmpdir(), 'routecodex-v3-openai-chat-codec-red-'));
  try {
    for (const item of ['v3', 'docs', 'scripts', 'package.json']) cpSync(resolve(repoRoot, item), join(root, item), { recursive: true, filter: source => !source.includes('/target/') && !source.includes('/build-control/') });
    const target = join(root, relative);
    const source = readFileSync(target, 'utf8');
    if (!source.includes(from)) throw new Error(`${name}: fixture source missing`);
    writeFileSync(target, source.split(from).join(to));
    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
    const output = `${result.stdout ?? ''}\n${result.stderr ?? ''}`;
    if (result.status === 0) failures.push(`${name}: gate unexpectedly passed`);
    else if (!diagnostic.test(output)) failures.push(`${name}: wrong diagnostic: ${output.slice(-600)}`);
  } finally { rmSync(root, { recursive: true, force: true }); }
}
if (failures.length) {
  console.error('[test:v3-openai-chat-codec-characterization-red-fixtures] failed');
  failures.forEach(failure => console.error(`- ${failure}`));
  process.exit(1);
}
console.log(`[test:v3-openai-chat-codec-characterization-red-fixtures] ok (${fixtures.length} forbidden mutations rejected)`);