#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { basename, resolve } from 'node:path';
import { mergedModuleSource } from './rust-module-surface.mjs';

if (basename(process.cwd()) === 'v3') process.chdir(resolve(process.cwd(), '..'));

const root = process.cwd();

const runtimePath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs';
const relayCorePath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs';
const relaySharedPath = 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs';
const relayIngressPath = 'v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs';
const hubPath = 'v3/crates/routecodex-v3-runtime/src/hub_v1.rs';
const testsPath = 'v3/crates/routecodex-v3-runtime/tests/openai_chat_relay_runtime_integration.rs';
const designPath = 'docs/goals/v3-openai-chat-relay-runtime-integration-test-design.md';
const serverPath = 'v3/crates/routecodex-v3-server/src/lib.rs';
const serverExecutorsPath = 'v3/crates/routecodex-v3-server/src/executors.rs';
const serverTestsPath = 'v3/crates/routecodex-v3-server/tests/openai_chat_relay_controlled.rs';
const functionMapPath = 'docs/architecture/v3-function-map.yml';
const mainlineMapPath = 'docs/architecture/v3-mainline-call-map.yml';
const resourceMapPath = 'docs/architecture/v3-resource-operation-map.yml';
const verificationMapPath = 'docs/architecture/v3-verification-map.yml';
const manifestPath = 'docs/architecture/manifests/v3.openai_chat_relay.controlled_runtime.mainline.yml';
const wikiPath = 'docs/architecture/wiki/v3-openai-chat-relay-controlled-runtime.md';
const wikiHtmlPath = 'docs/architecture/wiki/html/v3-openai-chat-relay-controlled-runtime.html';
const runtime = readFileSync(runtimePath, 'utf8');
const relayCore = readFileSync(relayCorePath, 'utf8');
// 扫描面 = 母文件 + 子模块实现（拆分后实现迁入 relay_runtime_shared/）。
const relayShared = mergedModuleSource(root, relaySharedPath, (file) => readFileSync(file, 'utf8'));
// 入站 trace 锚点的真实 owner 是 ingress 算子。
const relayIngress = readFileSync(relayIngressPath, 'utf8');
const runtimeSurface = `${runtime}\n${relayCore}\n${relayShared}`;
const hub = readFileSync(hubPath, 'utf8');
const tests = readFileSync(testsPath, 'utf8');
const design = readFileSync(designPath, 'utf8');
const server = readFileSync(serverPath, 'utf8');
const serverExecutors = readFileSync(serverExecutorsPath, 'utf8');
const serverSurface = `${server}\n${serverExecutors}`;
const serverTests = readFileSync(serverTestsPath, 'utf8');
const functionMap = readFileSync(functionMapPath, 'utf8');
const mainlineMap = readFileSync(mainlineMapPath, 'utf8');
const resourceMap = readFileSync(resourceMapPath, 'utf8');
const verificationMap = readFileSync(verificationMapPath, 'utf8');
const manifest = readFileSync(manifestPath, 'utf8');
const wiki = readFileSync(wikiPath, 'utf8');
const wikiHtml = readFileSync(wikiHtmlPath, 'utf8');
const openaiServer = serverExecutors.slice(
  serverExecutors.indexOf('fn openai_chat_relay_output_response'),
  serverExecutors.indexOf('fn anthropic_relay_output_response'),
);
const failures = [];

for (const phrase of [
  'execute_v3_openai_chat_relay_runtime',
  'compile_v3_hub_v1_static_registry()',
  'plan_and_govern_relay_request',
  'build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04',
  'build_v3_hub_req_target_06_from_v3_hub_req_execution_05',
  'run_provider_request_outbound',
  'provider_wire_protocol_for_selected_candidate',
  'bind_v3_selected_business_auth_kind',
  'crate::attempt_recovery::send_with_recovery(',
  'build_v3_provider_resp_inbound_01_raw',
  'AdjustProviderPrivateResponseGraphOperator::new',
  'build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request',
  'GovernChatResponseGraphOperator::new',
  'InverseProjectClientResponseOperator::new',
  'FrameCommittedClientResponseJsonOperator::new',
  'V3_ERROR_CHAIN_NODE_IDS',
  'SseIncrementalDecoder',
]) requireText(runtimeSurface, `${runtimePath}+${relayCorePath}+${relaySharedPath}`, phrase);

for (const node of [
  'V3HubReqInbound01ClientRaw', 'V3HubReqInbound02Normalized',
  'V3HubReqChatProcess04Governed',
  'V3HubReqExecution05Planned', 'V3HubReqTarget06Resolved',
  'V3HubReqOutbound07ProviderSemantic', 'ProviderReqCompat06ProviderCompat',
  'V3ProviderReqOutbound08WirePayload',
  'V3ProviderReqOutbound09TransportRequest', 'V3ProviderRespInbound01Raw',
  'ProviderRespCompat02ProviderCompat', 'V3HubRespInbound02Normalized',
  'V3HubRespChatProcess03Governed',
  'V3HubRespOutbound05ClientSemantic',
  'V3ServerRespOutbound06ClientFrame',
]) requireText(`${runtimeSurface}\n${relayIngress}`, `${runtimePath}+${relayCorePath}+${relaySharedPath}+${relayIngressPath}`, 'trace.push("' + node + '")');

for (const phrase of [
  'json_runtime_executes_one_hub_lifecycle_and_preserves_chat_semantics',
  'sse_runtime_preserves_split_frames_tool_delta_terminal_and_done_order',
  'sse_provider_attempt_is_not_committed_before_provider_terminal',
  'sse_done_before_terminal_fails_and_terminal_without_done_succeeds',
  'provider_error_enters_error01_06_without_success_projection',
  'request_business_names_are_preserved_before_provider_transport',
]) requireText(tests, testsPath, phrase);
for (const phrase of [
  'server_executes_controlled_json_sse_error_and_isolation_without_second_owner',
  '/v1/chat/completions',
  'provider semantic frames must remain client-invisible until terminal validation',
  'metadata_center',
]) requireText(serverTests, serverTestsPath, phrase);
for (const phrase of ['Red baseline', 'MissingStatus', 'does not prove live provider compatibility']) {
  requireText(design, designPath, phrase);
}
for (const [text, owner, phrases] of [
  [functionMap, functionMapPath, ['feature_id: v3.openai_chat_relay_runtime_integration', 'v3.openai_chat.client_sse_stream']],
  [mainlineMap, mainlineMapPath, ['chain_id: v3.openai_chat_relay.controlled_runtime', 'v3-openai-chat-relay-15']],
  [resourceMap, resourceMapPath, ['resource_id: v3.openai_chat.client_sse_stream', 'allowed_readers: [openai_chat_relay_output_response]']],
  [verificationMap, verificationMapPath, ['feature_id: v3.openai_chat_relay_runtime_integration', 'SSE provider attempts remain client-invisible until one attempt reaches a valid terminal']],
  [manifest, manifestPath, ['lifecycle_id: v3.openai_chat_relay.controlled_runtime', 'V3ServerRespOutbound06ClientFrame']],
  [wiki, wikiPath, ['Single lifecycle', 'typed committed stream', 'Live provider compatibility']],
  [wikiHtml, wikiHtmlPath, ['Canonical Markdown source:', 'V3 OpenAI Chat Relay Controlled Runtime', 'client-invisible until a valid terminal', 'No fallback']],
]) for (const phrase of phrases) requireText(text, owner, phrase);
requireText(hub, hubPath, 'mod openai_chat_relay_runtime;');
for (const phrase of [
  'execute_v3_openai_chat_relay_runtime_with_default_transport',
  'project_v3_protocol_stream_error_frame_if_requested',
  'v3_client_sse_body(',
]) requireText(serverSurface, `${serverPath}+${serverExecutorsPath}`, phrase);
forbid(openaiServer, serverExecutorsPath, [
  /client_response[\s\S]{0,200}get\("events"\)/,
  /openai_chat_relay_output_response[\s\S]{0,1200}(?:choices|tool_calls|finish_reason)/,
]);

forbid(runtimeSurface, `${runtimePath}+${relayCorePath}+${relaySharedPath}`, [
  /\bfallback\b/i,
  /ResponsesDirect(?:Runtime|11Policy)|execute_v3_responses_direct/i,
  /dynamic[_ -]?hook|libloading|read_dir/i,
  /serde_json::(?:to_value|from_value|to_string)\([^)]*payload/i,
  /into_body_bytes|collect::<Vec<u8>>|bodyText|sse_frames/i,
  /debug_snapshot|resource_handle|continuation_owner/,
  /["']metadata_center["']\s*:/,
]);

if (failures.length) {
  console.error('[verify:v3-openai-chat-relay-runtime-integration] failed');
  for (const failure of failures) console.error('- ' + failure);
  process.exit(1);
}
console.log('[verify:v3-openai-chat-relay-runtime-integration] ok');

function requireText(text, owner, phrase) {
  if (!text.includes(phrase)) failures.push(owner + ': missing ' + phrase);
}
function forbid(text, owner, patterns) {
  for (const pattern of patterns) if (pattern.test(text)) failures.push(owner + ': forbidden ' + pattern);
}
