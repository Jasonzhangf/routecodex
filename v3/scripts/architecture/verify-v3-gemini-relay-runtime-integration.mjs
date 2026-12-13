#!/usr/bin/env node
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import YAML from 'yaml';

const cwd = process.cwd();
const root = existsSync(resolve(cwd, 'v3/crates'))
  ? cwd
  : existsSync(resolve(cwd, 'crates'))
    ? resolve(cwd, '..')
    : resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const failures = [];

const runtimePath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs';
const relayCorePath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs';
const relaySharedPath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs';
const relayIngressPath = 'v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs';
const codecPath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs';
const hubPath = 'v3/crates/routecodex-v3-runtime/src/hub_v1.rs';
const testsPath = 'v3/crates/routecodex-v3-runtime/tests/gemini_relay_runtime_integration.rs';
const designPath = 'docs/goals/v3-gemini-relay-runtime-integration-test-design.md';
const serverPath = 'v3/crates/routecodex-v3-server/src/lib.rs';
const serverExecutorsPath = 'v3/crates/routecodex-v3-server/src/executors.rs';
const nonResponsesHandlerPath = 'v3/crates/routecodex-v3-server/src/handlers/non_responses.rs';
const endpointHandlersPath = 'v3/crates/routecodex-v3-server/src/endpoint_handlers.rs';
const serverTestsPath = 'v3/crates/routecodex-v3-server/tests/gemini_relay_controlled.rs';
const configValidatePath = 'v3/crates/routecodex-v3-config/src/validate.rs';
const configTestsPath = 'v3/crates/routecodex-v3-config/tests/config_v3_contract.rs';
const virtualRouterPath = 'v3/crates/routecodex-v3-virtual-router/src/lib.rs';
const functionMapPath = 'docs/architecture/v3-function-map.yml';
const mainlineMapPath = 'docs/architecture/v3-mainline-call-map.yml';
const resourceMapPath = 'docs/architecture/v3-resource-operation-map.yml';
const verificationMapPath = 'docs/architecture/v3-verification-map.yml';
const manifestPath = 'docs/architecture/manifests/v3.gemini_relay.controlled_runtime.mainline.yml';
const entryBindingManifestPath = 'docs/architecture/manifests/v3.entry_protocol_endpoint_binding.mainline.yml';
const wikiPath = 'docs/architecture/wiki/v3-gemini-relay-controlled-runtime.md';
const wikiHtmlPath = 'docs/architecture/wiki/html/v3-gemini-relay-controlled-runtime.html';
const packagePath = 'package.json';

const runtime = read(runtimePath);
const relayCore = read(relayCorePath);
const relayShared = read(relaySharedPath);
const relayIngress = read(relayIngressPath);
const runtimeSurface = `${runtime}\n${relayCore}\n${relayShared}`;
const codec = read(codecPath);
const hub = read(hubPath);
const tests = read(testsPath);
const design = read(designPath);
const server = read(serverPath);
const serverExecutors = read(serverExecutorsPath);
const nonResponsesHandler = read(nonResponsesHandlerPath);
const endpointHandlers = read(endpointHandlersPath);
const serverSurface = `${server}\n${serverExecutors}\n${nonResponsesHandler}\n${endpointHandlers}`;
const serverTests = read(serverTestsPath);
const configValidate = read(configValidatePath);
const configTests = read(configTestsPath);
const virtualRouter = read(virtualRouterPath);
const functionMap = read(functionMapPath);
const mainlineMap = read(mainlineMapPath);
const resourceMap = read(resourceMapPath);
const verificationMap = read(verificationMapPath);
const manifest = read(manifestPath);
const entryBindingManifest = read(entryBindingManifestPath);
const wiki = read(wikiPath);
const wikiHtml = read(wikiHtmlPath);
const packageJson = read(packagePath);

requirePackageScript('test:v3-gemini-relay-runtime-integration', 'CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs -p routecodex-v3-runtime --test gemini_relay_runtime_integration -- --nocapture && CARGO_NET_OFFLINE=true node v3/scripts/run-v3-cargo-test.mjs -p routecodex-v3-server --test gemini_relay_controlled -- --nocapture');
requirePackageScript('verify:v3-gemini-relay-runtime-integration', 'node v3/scripts/architecture/verify-v3-gemini-relay-runtime-integration.mjs');
requirePackageScript('test:v3-gemini-relay-runtime-integration-red-fixtures', 'node v3/scripts/tests/v3-gemini-relay-runtime-integration-red-fixtures.mjs');

for (const phrase of [
  'execute_v3_gemini_relay_runtime_with_default_transport',
  'execute_v3_gemini_relay_runtime',
  'compile_v3_hub_v1_static_registry()',
  'V3HubEntryProtocol::Gemini',
  'V3HubProviderWireProtocol::Gemini',
  'plan_and_govern_relay_request',
  'build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04',
  'build_v3_hub_req_target_06_from_v3_hub_req_execution_05',
  'run_provider_request_outbound',
  'build_v3_gemini_transport_09',
  'target.wire_model',
  'build_v3_provider_resp_inbound_01_raw',
  'NormalizeProviderResponseGraphOperator::new',
  'GovernChatResponseGraphOperator::new',
  'InverseProjectClientResponseOperator::new',
  'FrameCommittedClientResponseJsonOperator::new',
  'V3_ERROR_CHAIN_NODE_IDS',
  'SseIncrementalDecoder',
  'Gemini SSE ended without terminal finishReason',
  'Gemini SSE emitted a frame after terminal finishReason',
  'gemini_model_from_endpoint_path',
  'execute_v3_relay_runtime_with_chat_process_refill::<',
]) requireText(runtimeSurface, `${runtimePath}+${relayCorePath}+${relaySharedPath}`, phrase);

for (const node of [
  'V3HubReqInbound01ClientRaw', 'V3HubReqInbound02Normalized',
  'V3HubReqChatProcess04Governed',
  'V3HubReqExecution05Planned', 'V3HubReqTarget06Resolved',
  'V3HubReqOutbound07ProviderSemantic', 'ProviderReqCompat06ProviderCompat',
  'V3ProviderReqOutbound08WirePayload',
  'V3ProviderReqOutbound09TransportRequest',
]) requireText(`${runtimeSurface}\n${relayIngress}`, `${runtimePath}+${relayCorePath}+${relaySharedPath}+${relayIngressPath}`, 'trace.push("' + node + '")');

// The committed SSE path appends the response chain in a single ordered operation.
const responseNodes = [
  'V3ProviderRespInbound01Raw',
  'ProviderRespCompat02ProviderCompat', 'V3HubRespInbound02Normalized',
  'V3HubRespChatProcess03Governed',
  'V3HubRespOutbound05ClientSemantic',
  'V3ServerRespOutbound06ClientFrame',
];
if (!/^\s*push_sse_response_chain_trace\(&mut trace\);\s*return Ok\(C::assemble_sse_output\(/m.test(relayCore)) {
  failures.push(relayCorePath + ': missing push_sse_response_chain_trace before SSE output');
}
const responseTrace = slice(relayShared, 'pub fn push_sse_response_chain_trace(', '\n}');
requireText(responseTrace.replace(/\s+/g, ''), relaySharedPath,
  'trace.extend([' + responseNodes.map(node => JSON.stringify(node)).join(',') + ',]);');

for (const phrase of [
  'json_runtime_executes_one_hub_lifecycle_and_preserves_gemini_semantics',
  'json_function_call_governance_preserves_gemini_name_mapping',
  'sse_runtime_commits_complete_attempt_only_after_provider_terminal',
  'first Gemini SSE frame',
  'malformed_non_terminal_and_post_terminal_sse_fail_explicitly',
  'provider_http_failure_reselects_next_candidate_before_client_projection',
  'final_provider_error_stays_health_neutral_and_terminal',
  'malformed_provider_error_body_projects_explicit_error_not_fallback',
  'business_names_reach_provider_without_steering_typed_target',
  'response_business_names_are_preserved_for_json_and_sse',
]) requireText(tests, testsPath, phrase);
for (const phrase of [
  'server_executes_controlled_json_sse_error_and_isolation_without_second_owner',
  '/v1beta/models/gemini-wire:generateContent',
  'Body::from_stream(stream)',
  'metadata_center',
]) requireText(serverTests, serverTestsPath, phrase);
for (const phrase of ['White-box Matrix', 'Runtime Module Black-box', 'Server Loopback Black-box', 'Known Gaps', 'No real Gemini provider']) {
  requireText(design, designPath, phrase);
}

for (const [text, owner, phrases] of [
  [functionMap, functionMapPath, ['feature_id: v3.gemini_relay_runtime_integration', 'v3.gemini.client_sse_stream']],
  [mainlineMap, mainlineMapPath, ['chain_id: v3.gemini_relay.controlled_runtime', 'v3-gemini-relay-15', 'execute_v3_non_responses_protocol_branch', 'execute_v3_gemini_relay_runtime_with_active_keys']],
  [resourceMap, resourceMapPath, ['resource_id: v3.gemini.client_sse_stream', 'allowed_readers: [gemini_relay_output_response]']],
  [verificationMap, verificationMapPath, ['feature_id: v3.gemini_relay_runtime_integration', 'malformed SSE JSON non-terminal stream end and frames after terminal finishReason', 'fail explicitly']],
  [manifest, manifestPath, ['lifecycle_id: v3.gemini_relay.controlled_runtime', 'V3ServerRespOutbound06ClientFrame', 'v3-gemini-relay-15']],
  [wiki, wikiPath, ['Single lifecycle', 'Body::from_stream', 'Live Gemini provider compatibility', 'No fallback']],
  [wikiHtml, wikiHtmlPath, ['Canonical Markdown source:', 'V3 Gemini Relay Controlled Runtime', 'Body::from_stream', 'No fallback']],
  [entryBindingManifest, entryBindingManifestPath, ['entry_protocol: gemini', 'execution_mode: direct', 'implementation_status: implemented', 'execute_v3_gemini_direct_server_outcome']],
]) for (const phrase of phrases) requireText(text, owner, phrase);

requireText(hub, hubPath, 'mod gemini_relay_runtime;');
for (const phrase of [
  'execute_v3_gemini_relay_runtime_with_default_transport',
  'V3SseClientProtocol::Gemini',
  'V3Server16Body::Sse(client_stream) => v3_live_client_sse_body(',
  'entry_protocol_binding_for_endpoint(&path)',
  'entry_protocol == "gemini"',
  'execute_v3_gemini_relay_runtime_with_active_keys',
]) requireText(serverSurface, `${serverPath}+${serverExecutorsPath}+${nonResponsesHandlerPath}+${endpointHandlersPath}`, phrase);
for (const phrase of [
  'expected_entry_protocol_execution_mode',
  'gemini entry protocol must be direct or relay',
  'execute_v3_gemini_relay_runtime_with_default_transport',
]) requireText(configValidate + '\n' + configTests, 'routecodex-v3-config', phrase);
for (const phrase of [
  'protocol_from_endpoint',
  'endpoint.starts_with("/v1beta/models/")',
  'return "gemini".to_string();',
]) requireText(virtualRouter, virtualRouterPath, phrase);
for (const phrase of [
  'characterize_v3_gemini_client_input_to_hub_semantic',
  'characterize_v3_gemini_hub_semantic_to_provider_wire',
  'characterize_v3_gemini_provider_raw_to_hub_response_semantic',
  'characterize_v3_gemini_hub_response_semantic_to_client_projection',
]) requireText(codec, codecPath, phrase);

const geminiServerProjection = slice(serverExecutors, 'fn gemini_relay_output_response', 'fn anthropic_relay_output_response');
forbid(geminiServerProjection, serverExecutorsPath, [
  /client_response[\s\S]{0,220}get\("candidates"\)/,
  /gemini_relay_output_response[\s\S]{0,1500}(?:functionCall|finishReason|usageMetadata|candidates)/,
]);

forbid(runtimeSurface, `${runtimePath}+${relayCorePath}+${relaySharedPath}`, [
  /\bfallback\b/i,
  /ResponsesDirect(?:Runtime|11Policy)|execute_v3_responses_direct/i,
  /dynamic[_ -]?hook|libloading|read_dir/i,
  /into_body_bytes|collect::<Vec<u8>>|bodyText|sse_frames/i,
  /debug_snapshot|metadata_center|resource_handle|continuation_owner/,
]);

verifyYamlManifest();

if (failures.length) {
  console.error('[verify:v3-gemini-relay-runtime-integration] failed');
  for (const failure of failures) console.error('- ' + failure);
  process.exit(1);
}
console.log('[verify:v3-gemini-relay-runtime-integration] ok');

function read(path) {
  try { return readFileSync(resolve(root, path), 'utf8'); }
  catch (error) { failures.push(path + ': missing or unreadable: ' + error.message); return ''; }
}
function requireText(text, owner, phrase) {
  if (!text.includes(phrase)) failures.push(owner + ': missing ' + phrase);
}
function forbid(text, owner, patterns) {
  for (const pattern of patterns) if (pattern.test(text)) failures.push(owner + ': forbidden ' + pattern);
}
function slice(text, from, to) {
  const start = text.indexOf(from);
  if (start < 0) return '';
  const end = text.indexOf(to, start + from.length);
  return end >= 0 ? text.slice(start, end) : text.slice(start);
}
function requirePackageScript(name, expectedCommand) {
  try {
    const parsed = JSON.parse(packageJson);
    if (parsed.scripts?.[name] !== expectedCommand) failures.push(packagePath + ': script ' + name + ' must be ' + expectedCommand);
  } catch (error) {
    failures.push(packagePath + ': JSON parse failed: ' + error.message);
  }
}
function verifyYamlManifest() {
  let parsed;
  try { parsed = YAML.parse(manifest); }
  catch (error) { failures.push(manifestPath + ': YAML parse failed: ' + error.message); return; }
  if (parsed?.lifecycle_id !== 'v3.gemini_relay.controlled_runtime') failures.push(manifestPath + ': lifecycle_id mismatch');
  if (parsed?.owner_feature_id !== 'v3.gemini_relay_runtime_integration') failures.push(manifestPath + ': owner_feature_id mismatch');
  const edges = Array.isArray(parsed?.edges) ? parsed.edges : [];
  for (const index of [1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 17]) {
    const step = 'v3-gemini-relay-' + String(index).padStart(2, '0');
    if (!edges.some((edge) => edge?.step_id === step && edge?.status === 'anchored')) failures.push(manifestPath + ': missing anchored edge ' + step);
  }
}
