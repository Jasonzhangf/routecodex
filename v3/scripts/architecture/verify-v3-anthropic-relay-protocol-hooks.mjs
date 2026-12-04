#!/usr/bin/env node
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';

const root = process.cwd();
const sourcePath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_hooks.rs';
const source = readFileSync(resolve(root, sourcePath), 'utf8');
const closeoutPath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime/response_closeout.rs';
const codecPath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs';
const hub = readFileSync(resolve(root, 'v3/crates/routecodex-v3-runtime/src/hub_v1.rs'), 'utf8');
const tests = readFileSync(
  resolve(root, 'v3/crates/routecodex-v3-runtime/tests/hub_anthropic_relay_protocol_hooks.rs'),
  'utf8',
);
const failures = [];

function fail(message) {
  failures.push(message);
}

function requireAll(text, owner, phrases) {
  for (const phrase of phrases) {
    if (!text.includes(phrase)) fail(`${owner}: missing ${phrase}`);
  }
}

function forbidAll(text, owner, patterns) {
  for (const pattern of patterns) {
    if (pattern.test(text)) fail(`${owner}: forbidden ${pattern}`);
  }
}

function rustFiles(relative) {
  const absolute = resolve(root, relative);
  const files = [];
  for (const entry of readdirSync(absolute)) {
    const path = join(absolute, entry);
    if (statSync(path).isDirectory()) files.push(...rustFiles(join(relative, entry)));
    else if (entry.endsWith('.rs')) files.push(path);
  }
  return files;
}

requireAll(source, sourcePath, [
  'run_v3_anthropic_relay_runtime_req_inbound',
  'V3HubReqInbound01ClientRaw',
  'V3HubReqInbound02Normalized',
  'build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01',
  'encode_v3_anthropic_request_as_responses_semantic',
  'entry_protocol != V3HubEntryProtocol::Anthropic',
  'EntryProtocolNotAnthropic',
]);
requireAll(readFileSync(resolve(root, closeoutPath), 'utf8'), closeoutPath, [
  'let client_response = crate::hub_v1::relay_runtime_core::run_v3_relay_response_json_graph(',
  'project_client_response(&payload)',
  'Ok((client_response, V3RuntimeStreamObservation::default()))',
]);
requireAll(readFileSync(resolve(root, codecPath), 'utf8'), codecPath, [
  '    validate_v3_anthropic_hub_response_payload_for_client_projection(',
]);
forbidAll(source, sourcePath, [
  /characterize_v3_anthropic_hub_semantic_to_provider_wire/,
  /characterize_v3_anthropic_provider_raw_to_hub_response_semantic/,
  /V3AnthropicRelayReqInboundNormalized|V3AnthropicRelayClientProjection/,
  /V3HubProviderWireProtocol::Anthropic/,
  /V3ProviderReqOutbound09TransportRequest/,
  /V3ServerRespOutbound06ClientFrame/,
  /routecodex_v3_server|routecodex_v3_provider_responses|reqwest|axum/,
  /provider[_-]?family|model[_-]?prefix/i,
  /dynamic[_-]?hook|discover[_-]?hook/i,
  /fallback/i,
  /serde_json::(?:to_string|to_vec|from_str|from_slice)/,
  /\.payload\.clone\s*\(|\.0\.clone\s*\(/,
]);

requireAll(hub, 'fixed Hub v1 module registry', [
  'mod anthropic_relay_hooks;',
  'pub use anthropic_relay_hooks::*;',
]);
requireAll(tests, 'focused Anthropic Relay hook tests', [
  'anthropic_entry_req_inbound_hook_normalizes_to_chat_extension_before_req04',
  'anthropic_request_hook_rejects_the_wrong_client_protocol',
  'business_names_are_preserved_by_anthropic_request_normalization',
  'V3HubEntryProtocol::Anthropic',
  'V3HubEntryProtocol::Responses',
  'metadata_center',
  'debug_snapshot',
  'provider_protocol',
  'resource_handle',
]);

for (const path of [
  ...rustFiles('v3/crates/routecodex-v3-server/src'),
  ...rustFiles('v3/crates/routecodex-v3-provider-responses/src'),
]) {
  const text = readFileSync(resolve(root, path), 'utf8');
  if (/compile_v3_anthropic_relay_protocol_hooks|V3AnthropicRelayProtocolHooks/.test(text)) {
    fail(`${path}: Anthropic Relay hook slice cannot be wired into Server or Provider transport`);
  }
}

if (failures.length) {
  console.error('[verify:v3-anthropic-relay-protocol-hooks] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log('[verify:v3-anthropic-relay-protocol-hooks] ok');
