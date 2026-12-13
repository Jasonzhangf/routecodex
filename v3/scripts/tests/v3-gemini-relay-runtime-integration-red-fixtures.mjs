#!/usr/bin/env node
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const cwd = process.cwd();
const repo = existsSync(resolve(cwd, 'v3/crates'))
  ? cwd
  : existsSync(resolve(cwd, 'crates'))
    ? resolve(cwd, '..')
    : cwd;
const verifier = resolve(repo, 'v3/scripts/architecture/verify-v3-gemini-relay-runtime-integration.mjs');
const runtime = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs';
const relayCore = 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs';
const relayShared = 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs';
const ingress = 'v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs';
const server = 'v3/crates/routecodex-v3-server/src/executors.rs';
const entryBindingManifest = 'docs/architecture/manifests/v3.entry_protocol_endpoint_binding.mainline.yml';
const virtualRouter = 'v3/crates/routecodex-v3-virtual-router/src/lib.rs';
const cases = [
  ['missing ingress', ingress, 'trace.push("V3HubReqInbound02Normalized");', '', /V3HubReqInbound02Normalized/],
  ['unbound SSE trace', relayCore, 'push_sse_response_chain_trace(&mut trace);', '', /push_sse_response_chain_trace/],
  ['missing response governance', relayShared, '\n        "V3HubRespChatProcess03Governed",', '', /V3HubRespChatProcess03Governed/],
  ['missing Req06', relayCore, '        trace.push("V3HubReqTarget06Resolved");', '', /V3HubReqTarget06Resolved/],
  ['fallback added', relayCore, 'let mut trace = Vec::with_capacity(17);', 'let fallback = true; let mut trace = Vec::with_capacity(17);', /fallback/],
  ['Responses Direct re-entry', relayCore, 'let mut trace = Vec::with_capacity(17);', 'let _ = "ResponsesDirect11Policy"; let mut trace = Vec::with_capacity(17);', /ResponsesDirect/],
  ['dynamic hooks', relayCore, 'compile_v3_hub_v1_static_registry()', 'std::fs::read_dir(".").unwrap(); compile_v3_hub_v1_static_registry()', /read_dir|dynamic/],
  ['raw SSE materialization', runtime, 'super::relay_runtime_shared::drive_v3_relay_sse_stream(', 'let sse_frames = Vec::new(); super::relay_runtime_shared::drive_v3_relay_sse_stream(', /sse_frames/],
  ['Server Gemini semantic parse', server, 'pub(crate) fn gemini_relay_output_response(\n    output: V3GeminiRelayRuntimeOutput,\n    stream_console_finalizer: Option<V3SseConsoleFinalizer>,\n    keepalive_interval: Duration,\n    requested_stream: bool,\n) -> Response<Body> {', 'pub(crate) fn gemini_relay_output_response(\n    output: V3GeminiRelayRuntimeOutput,\n    stream_console_finalizer: Option<V3SseConsoleFinalizer>,\n    keepalive_interval: Duration,\n    requested_stream: bool,\n) -> Response<Body> {\n    let _semantic_parse = "finishReason";', /finishReason/],
  ['binding regresses to pending', entryBindingManifest, '    execution_mode: direct\n    implementation_status: implemented\n    owner_feature_id: v3.gemini_relay_runtime_integration\n    runtime_owner_symbol: execute_v3_gemini_direct_server_outcome\n    runtime_owner_path: v3/crates/routecodex-v3-server/src/executors.rs', '    execution_mode: pending_not_implemented\n    implementation_status: pending_not_implemented\n    owner_feature_id: v3.entry_protocol_endpoint_binding\n    pending_owner: execute_v3_foundation_pending_runtime', /execution_mode: direct|execute_v3_gemini_direct_server_outcome/],
  ['internal carrier leak', runtime, 'use super::*;', 'const INTERNAL_CARRIER: &str = "metadata_center";\nuse super::*;', /metadata_center/],
  ['Relay dispatch binding bypass', 'v3/crates/routecodex-v3-server/src/handlers/non_responses.rs', 'routecodex_v3_runtime::execute_v3_gemini_relay_runtime_with_active_keys(', 'routecodex_v3_runtime::execute_v3_gemini_relay_runtime(', /execute_v3_gemini_relay_runtime_with_active_keys/],
];
const copied = [
  runtime,
  relayCore,
  relayShared,
  ingress,
  'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs',
  'v3/crates/routecodex-v3-runtime/src/hub_v1.rs',
  'v3/crates/routecodex-v3-runtime/tests/gemini_relay_runtime_integration.rs',
  'docs/goals/v3-gemini-relay-runtime-integration-test-design.md',
  server,
  'v3/crates/routecodex-v3-server/src/lib.rs',
  'v3/crates/routecodex-v3-server/src/handlers/non_responses.rs',
  'v3/crates/routecodex-v3-server/src/endpoint_handlers.rs',
  'v3/crates/routecodex-v3-server/tests/gemini_relay_controlled.rs',
  'v3/crates/routecodex-v3-config/src/validate.rs',
  'v3/crates/routecodex-v3-config/tests/config_v3_contract.rs',
  virtualRouter,
  'docs/architecture/v3-function-map.yml',
  'docs/architecture/v3-mainline-call-map.yml',
  'docs/architecture/v3-resource-operation-map.yml',
  'docs/architecture/v3-verification-map.yml',
  'docs/architecture/manifests/v3.gemini_relay.controlled_runtime.mainline.yml',
  entryBindingManifest,
  'docs/architecture/wiki/v3-gemini-relay-controlled-runtime.md',
  'docs/architecture/wiki/html/v3-gemini-relay-controlled-runtime.html',
  'package.json',
];
function copyPath(root, path) {
  const target = resolve(root, path);
  mkdirSync(dirname(target), { recursive: true });
  cpSync(resolve(repo, path), target, { recursive: true });
}
const failures = [];
for (const [name, file, from, to, diagnostic] of cases) {
  const root = mkdtempSync(join(tmpdir(), 'v3-gemini-relay-red-'));
  try {
    for (const path of copied) copyPath(root, path);
    const target = resolve(root, file);
    const source = readFileSync(target, 'utf8');
    if (!source.includes(from)) throw new Error(name + ': mutation source missing');
    writeFileSync(target, source.replace(from, to));
    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
    const output = (result.stdout || '') + '\n' + (result.stderr || '');
    if (result.status === 0) failures.push(name + ': verifier unexpectedly passed');
    else if (!diagnostic.test(output)) failures.push(name + ': wrong diagnostic: ' + output.slice(-700));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
if (failures.length) {
  console.error('[test:v3-gemini-relay-runtime-integration-red-fixtures] failed');
  for (const failure of failures) console.error('- ' + failure);
  process.exit(1);
}
console.log('[test:v3-gemini-relay-runtime-integration-red-fixtures] ok (' + cases.length + ' forbidden mutations rejected)');
