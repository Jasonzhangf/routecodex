#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import YAML from 'yaml';
import { attachProviderActionGateHelpers } from './v3-provider-action-gate-lib.mjs';

const v3Root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const root = process.env.ROUTECODEX_V3_SOURCE_ROOT
  ? path.resolve(process.env.ROUTECODEX_V3_SOURCE_ROOT)
  : path.resolve(v3Root, '..');
const failures = [];
const files = {
  terminal: 'v3/crates/routecodex-v3-protocols/src/sse_trees/sse_terminal_fsm.rs',
  gate: 'v3/crates/routecodex-v3-runtime/src/provider_action_gate.rs',
  gateFsm: 'v3/crates/routecodex-v3-runtime/src/provider_action_gate_fsm.rs',
  requestFsm: 'v3/crates/routecodex-v3-runtime/src/operation_runner/request_fsm.rs',
  policy: 'v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy.rs',
  policyHealth: 'v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy/health.rs',
  policyTests: 'v3/crates/routecodex-v3-runtime/src/provider_failure_runtime_policy/tests.rs',
  error: 'v3/crates/routecodex-v3-error/src/lib.rs',
  direct: 'v3/crates/routecodex-v3-runtime/src/kernel.rs',
  v3DirectCore: 'v3/crates/routecodex-v3-runtime/src/kernel/v3_direct_core.rs',
  responsesSseTree: 'v3/crates/routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs',
  directHelpers: 'v3/crates/routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs',
  directUnitTests: 'v3/crates/routecodex-v3-runtime/src/kernel/tests.rs',
  protocolModeLockTests: 'v3/crates/routecodex-v3-runtime/src/kernel/tests/protocol_mode_lock.rs',
  directExactPinTests: 'v3/crates/routecodex-v3-runtime/src/kernel/tests/exact_pin.rs',
  directSse: 'v3/crates/routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs',
  providerSseJsonCodec: 'v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/provider_sse_json_codec.rs',
  providerResponsesEventClassification:
    'v3/crates/routecodex-v3-runtime/src/hub_v1/sse_trees/provider_responses_event_classification.rs',
  responses: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs',
  responsesInner: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs',
  responsesFailures: 'v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_failures.rs',
  responsesRelayUnitTests: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_tests_extra.rs',
  serverConsole: 'v3/crates/routecodex-v3-server/src/console/impl_bulk.rs',
  responsesMaterializer: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs',
  responsesCodec: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs',
  openaiChat: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs',
  anthropic: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs',
  gemini: 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs',
  relayShared: 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs',
  relayCore: 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs',
  unifiedAttempt: 'v3/crates/routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs',
  server: 'v3/crates/routecodex-v3-server/src/lib.rs',
  serverTests: 'v3/crates/routecodex-v3-server/src/tests/mod.rs',
  gateTests: 'v3/crates/routecodex-v3-runtime/tests/provider_action_gate_contract.rs',
  sessionGateTests: 'v3/crates/routecodex-v3-runtime/tests/provider_action_gate_session_isolation_contract.rs',
  openaiChatTests: 'v3/crates/routecodex-v3-runtime/tests/openai_chat_relay_runtime_integration.rs',
  geminiTests: 'v3/crates/routecodex-v3-runtime/tests/gemini_relay_runtime_integration.rs',
  directSseTests: 'v3/crates/routecodex-v3-runtime/tests/responses_direct_tool_passthrough.rs',
  responsesRelayTests: 'v3/crates/routecodex-v3-runtime/tests/hub_relay_runtime_closeout.rs',
  directTests: 'v3/crates/routecodex-v3-runtime/tests/responses_direct_tool_passthrough.rs',
  errorTests: 'v3/crates/routecodex-v3-error/tests/typed_error05_terminal_contract.rs',
  functionMap: 'docs/architecture/v3-function-map.yml',
  resourceMap: 'docs/architecture/v3-resource-operation-map.yml',
  mainlineMap: 'docs/architecture/v3-mainline-call-map.yml',
  verificationMap: 'docs/architecture/v3-verification-map.yml',
  manifest: 'docs/architecture/manifests/v3.provider_action_gate.mainline.yml',
  wiki: 'docs/architecture/wiki/v3-provider-action-gate.md',
  plan: 'docs/goals/direct-relay-cross-request-error-storm-control-plan.md',
  packageJson: 'v3/package.json',
  workflow: '.github/workflows/test.yml',
};
const {
  abs,
  assertCallerInvokesCallee,
  assertExactStrings,
  assertIncludes,
  assertRustTest,
  assertWikiEdge,
  asArray,
  escapeRegExp,
  extractSingleMermaidBlock,
  extractWikiStepIds,
  findFunctionBody,
  maskCommentsAndStrings,
  parseYaml,
  read,
  requireOccurrenceCount,
  requireText,
  requiredV3Edges,
  simpleSymbol,
  stringSet,
} = attachProviderActionGateHelpers({ root, failures, files });




function verifyEdgeContract({ mapDoc, manifestDoc, chainId, requiredEdges, mapRel, manifestRel, v3 }) {
  const chain = asArray(mapDoc?.chains).find((row) => row?.chain_id === chainId);
  if (!chain) {
    failures.push(`${mapRel}: missing required chain ${chainId}`);
    return;
  }
  const mapEdges = asArray(chain.edges);
  if (mapEdges.length !== requiredEdges.length) {
    failures.push(`${mapRel}: ${chainId} must contain exactly ${requiredEdges.length} edges`);
  }
  const duplicateMapIds = mapEdges
    .map((edge) => edge?.step_id)
    .filter((stepId, index, all) => all.indexOf(stepId) !== index);
  if (duplicateMapIds.length > 0) {
    failures.push(`${mapRel}: duplicate edge IDs: ${[...new Set(duplicateMapIds)].join(', ')}`);
  }
  const mapIds = new Set(mapEdges.map((edge) => edge?.step_id));
  const requiredIds = new Set(requiredEdges.map((edge) => edge.step_id));
  for (const stepId of requiredIds) {
    if (!mapIds.has(stepId)) failures.push(`${mapRel}: missing required edge ${stepId}`);
  }
  for (const stepId of mapIds) {
    if (!requiredIds.has(stepId)) failures.push(`${mapRel}: unexpected edge ${stepId} in ${chainId}`);
  }
  const manifestEdges = asArray(manifestDoc?.edges);
  if (manifestEdges.length !== requiredEdges.length) {
    failures.push(`${manifestRel}: must contain exactly ${requiredEdges.length} edges`);
  }
  const duplicateManifestIds = manifestEdges
    .map((edge) => edge?.step_id)
    .filter((stepId, index, all) => all.indexOf(stepId) !== index);
  if (duplicateManifestIds.length > 0) {
    failures.push(
      `${manifestRel}: duplicate edge IDs: ${[...new Set(duplicateManifestIds)].join(', ')}`,
    );
  }
  const manifestIds = new Set(manifestEdges.map((edge) => edge?.step_id));
  for (const stepId of requiredIds) {
    if (!manifestIds.has(stepId)) failures.push(`${manifestRel}: missing required edge ${stepId}`);
  }
  for (const stepId of manifestIds) {
    if (!requiredIds.has(stepId)) failures.push(`${manifestRel}: unexpected edge ${stepId}`);
  }

  for (const required of requiredEdges) {
    const mapEdge = mapEdges.find((edge) => edge?.step_id === required.step_id);
    const manifestEdge = manifestEdges.find((edge) => edge?.step_id === required.step_id);
    if (!mapEdge || !manifestEdge) continue;
    for (const field of [
      'caller_symbol',
      'caller_file',
      'callee_symbol',
      'callee_file',
      'status',
      'owner_feature_id',
    ]) {
      if (mapEdge[field] !== required[field]) {
        failures.push(`${mapRel}: ${required.step_id}.${field} must equal ${required[field]}`);
      }
      if (manifestEdge[field] !== mapEdge[field]) {
        failures.push(`${manifestRel}: ${required.step_id}.${field} is out of sync with ${mapRel}`);
      }
    }
    const mapFrom = mapEdge.from_node;
    const mapTo = mapEdge.to_node;
    const manifestFrom = v3 ? manifestEdge.from : manifestEdge.from_node;
    const manifestTo = v3 ? manifestEdge.to : manifestEdge.to_node;
    if (mapFrom !== required.from_node || mapTo !== required.to_node) {
      failures.push(
        `${mapRel}: ${required.step_id} endpoints must be ${required.from_node} -> ${required.to_node}`,
      );
    }
    if (manifestFrom !== mapFrom || manifestTo !== mapTo) {
      failures.push(`${manifestRel}: ${required.step_id} endpoints are out of sync with ${mapRel}`);
    }
    assertCallerInvokesCallee(required);
  }
}

for (const rel of Object.values(files)) {
  if (!fs.existsSync(abs(rel))) failures.push(`${rel}: missing required file`);
}
const text = Object.fromEntries(Object.entries(files).map(([key, rel]) => [key, read(rel)]));
// 并行 worker 拆分：responses relay 执行函数迁至 responses_relay_runtime_inner.rs，
// gate 语义（provider 动作门禁/恢复）同时覆盖主文件与 inner 执行体。
text.responses = text.responses + '\n' + text.responsesInner;

function braceDepthAt(source, endIndex) {
  let depth = 0;
  for (let index = 0; index < endIndex; index += 1) {
    if (source[index] === '{') depth += 1;
    else if (source[index] === '}') depth -= 1;
  }
  return depth;
}

function findMatchingDelimiter(source, startIndex) {
  const open = source[startIndex];
  const close = { '{': '}', '(': ')', '[': ']' }[open];
  if (!close) return -1;
  let depth = 0;
  for (let index = startIndex; index < source.length; index += 1) {
    if (source[index] === open) depth += 1;
    else if (source[index] === close) {
      depth -= 1;
      if (depth === 0) return index;
    }
  }
  return -1;
}

function callArguments(source, open, close) {
  if (close < 0) return [];
  const args = [];
  let start = open + 1;
  for (let index = start; index < close; index += 1) {
    if ('{(['.includes(source[index])) {
      index = findMatchingDelimiter(source, index);
      if (index < 0) return [];
    } else if (source[index] === ',') {
      args.push(source.slice(start, index).trim());
      start = index + 1;
    }
  }
  const trailing = source.slice(start, close).trim();
  if (trailing) args.push(trailing);
  return args;
}

function parseRustMatchArms(block) {
  const arms = [];
  let start = 1;
  while (start < block.length - 1) {
    while (/[\s,]/u.test(block[start] ?? '') && start < block.length - 1) start += 1;
    if (start >= block.length - 1) break;
    const stack = [];
    let arrowIndex = -1;
    for (let index = start; index < block.length - 1; index += 1) {
      const char = block[index];
      if ('{(['.includes(char)) stack.push(char);
      else if ('})]'.includes(char)) stack.pop();
      else if (char === '=' && block[index + 1] === '>' && stack.length === 0) {
        arrowIndex = index;
        break;
      }
    }
    if (arrowIndex < 0) return null;
    let bodyStart = arrowIndex + 2;
    while (/\s/u.test(block[bodyStart] ?? '')) bodyStart += 1;
    let bodyEnd = bodyStart;
    if (block[bodyStart] === '{') {
      const close = findMatchingDelimiter(block, bodyStart);
      if (close < 0) return null;
      bodyEnd = close + 1;
    } else {
      while (bodyEnd < block.length - 1 && block[bodyEnd] !== ',') bodyEnd += 1;
    }
    arms.push({
      pattern: block.slice(start, arrowIndex).replace(/\s+/gu, ' ').trim(),
      body: block.slice(bodyStart, bodyEnd).trim(),
    });
    start = bodyEnd;
  }
  return arms;
}

function assertAnthropicPolicyBindingAndActionMatch(sharedBody) {
  const initializerPattern = /\blet\s+mut\s+result\s*=\s*match\s+crate::provider_failure_runtime_policy::run_v3_relay_provider_failure_policy_with_response_source_and_active_keys\s*\(/gu;
  const initializers = [...sharedBody.matchAll(initializerPattern)]
    .filter((match) => braceDepthAt(sharedBody, match.index) === 1);
  if (initializers.length !== 1) {
    failures.push(
      `${files.relayShared}: must bind the top-level policy result with let mut result = match run_v3_relay_provider_failure_policy_with_response_source(...).await`,
    );
    return;
  }
  const initializer = initializers[0];
  const callOpen = sharedBody.indexOf('(', initializer.index);
  const callClose = findMatchingDelimiter(sharedBody, callOpen);
  if (callClose < 0) {
    failures.push(`${files.relayShared}: cannot balance the top-level policy call`);
    return;
  }
  if (callArguments(sharedBody, callOpen, callClose)[8] !== 'response_processing_code') {
    failures.push(`${files.relayShared}: policy call must forward response_processing_code`);
  }
  const matchOpen = sharedBody.slice(callClose + 1).search(/^\s*\.await\s*\{/u);
  if (matchOpen < 0) {
    failures.push(`${files.relayShared}: top-level policy call must be awaited directly in the result match`);
    return;
  }
  const policyBlockOpen = callClose + 1 + matchOpen + sharedBody.slice(callClose + 1).match(/^\s*\.await\s*/u)[0].length;
  const policyBlockClose = findMatchingDelimiter(sharedBody, policyBlockOpen);
  if (policyBlockClose < 0) {
    failures.push(`${files.relayShared}: cannot balance the top-level policy result match`);
    return;
  }
  const policyArms = parseRustMatchArms(sharedBody.slice(policyBlockOpen, policyBlockClose + 1));
  if (!policyArms || policyArms.length === 0) {
    failures.push(`${files.relayShared}: cannot parse the top-level policy result match`);
    return;
  }
  const okArms = policyArms.filter((arm) => arm.pattern === 'Ok(result)');
  if (okArms.length !== 1 || okArms[0].body !== 'result') {
    failures.push(`${files.relayShared}: must return the policy Ok binding as Ok(result) => result`);
  }
  if (!/^\s*;/u.test(sharedBody.slice(policyBlockClose + 1))) {
    failures.push(`${files.relayShared}: policy result match must initialize a single binding`);
    return;
  }

  const directiveMatch = /\blet\s+directive\s*=\s*crate::operation_runner::resolve_request_error_step\s*\(\s*None\s*,\s*&result\.decision\.action\s*,/u.exec(
    sharedBody.slice(policyBlockClose + 1),
  );
  if (!directiveMatch) {
    failures.push(`${files.relayShared}: must forward &result.decision.action to resolve_request_error_step`);
    return;
  }
  const between = sharedBody.slice(policyBlockClose + 1, policyBlockClose + 1 + directiveMatch.index);
  const forbiddenBindingChange = /\b(?:let|const|var)\b[^;=]*\b(?:result|decision|action)\b[^;=]*=|\bresult\s*(?:\.\s*decision(?:\s*\.\s*action)?)?\s*=(?!=)|(?<![.\w])(?:decision|action)\s*=(?!=)/u;
  if (forbiddenBindingChange.test(between)) {
    failures.push(`${files.relayShared}: policy result must reach resolve_request_error_step unchanged`);
  }
  for (const variant of [
    'ContinueNextAttempt',
    'TerminalProjectProvider',
    'TerminalClientDisconnect',
    'TerminalRejectNonProvider',
  ]) {
    if (!sharedBody.includes(`V3RequestErrorStepDirective::${variant}`)) {
      failures.push(`${files.relayShared}: directive match must handle V3RequestErrorStepDirective::${variant}`);
    }
  }
  const step = findFunctionBody(text.requestFsm, 'request_error_step', files.requestFsm);
  const table = /\blet\s+rows\s*=\s*\[([\s\S]*?)\]\s*;\s*super::table_fsm::decide_one\s*\(\s*&rows\s*,/u.exec(step);
  if (!table || !/\buse\s+V3Error05ExecutionAction\s+as\s+Action\s*;/u.test(step)) {
    failures.push(`${files.requestFsm}: request_error_step must submit its typed rows to the shared engine`);
  }
  const keys = [...(table?.[1] ?? '').matchAll(/\(\s*Action::(\w+)\s*,\s*(None|Some\((?:true|false)\))\s*,/gu)]
    .map(([, action, qualification]) => `${action}:${qualification}`);
  for (const variant of [
    'ReevaluateTarget',
    'Reselect',
    'ProjectTerminal',
    'ClientDisconnected',
    'RejectNonProviderError',
  ]) {
    const qualifications = variant === 'ProjectTerminal' ? ['Some(true)', 'Some(false)'] : ['None'];
    for (const qualification of qualifications) {
      if (keys.filter(key => key === `${variant}:${qualification}`).length !== 1) {
        failures.push(`${files.requestFsm}: typed action match must handle V3Error05ExecutionAction::${variant} exactly once for ${qualification}`);
      }
    }
  }
  if (/\bWaitThenRetrySame\b/u.test(text.error) || /\bWaitThenRetrySame\b/u.test(text.requestFsm)) {
    failures.push('Error05 must not revive same-provider retry after request exclusion');
  }
}

function assertAnthropicTypedError05Binding() {
  const refillBody = findFunctionBody(
    text.anthropic,
    'execute_v3_anthropic_relay_runtime_inner_with_refill',
    files.anthropic,
  );
  if (!/execute_v3_relay_runtime_with_chat_process_refill_and_options\s*::\s*<\s*V3AnthropicRelayCodec\s*,/u.test(refillBody)) {
    failures.push(`${files.anthropic}: execute_v3_anthropic_relay_runtime_inner_with_refill must delegate to execute_v3_relay_runtime_with_chat_process_refill_and_options::<V3AnthropicRelayCodec, _>`);
  }
  const singleBody = findFunctionBody(
    text.anthropic,
    'execute_v3_anthropic_relay_single_attempt',
    files.anthropic,
  );
  if (!/execute_v3_relay_runtime_core\s*::\s*<\s*V3AnthropicRelayCodec\s*,/u.test(singleBody)) {
    failures.push(`${files.anthropic}: execute_v3_anthropic_relay_single_attempt must delegate to execute_v3_relay_runtime_core::<V3AnthropicRelayCodec, _>`);
  }
  assertCallerInvokesCallee({
    step_id: 'v3-provider-action-gate-anthropic-shared-delegation',
    caller_symbol: 'execute_v3_relay_runtime_core_resident',
    caller_file: files.relayCore,
    callee_symbol: 'handle_provider_failure_with_response_code_and_active_keys',
    callee_file: files.relayShared,
    call_witness: /\bhandle_provider_failure_with_response_code_and_active_keys\s*\(/u,
  });
  assertCallerInvokesCallee({
    step_id: 'v3-provider-action-gate-anthropic-typed-policy',
    caller_symbol: 'handle_provider_failure_with_response_code_and_active_keys',
    caller_file: files.relayShared,
    callee_symbol: 'run_v3_relay_provider_failure_policy_with_response_source_and_active_keys',
    callee_file: files.policy,
    call_witness: /\brun_v3_relay_provider_failure_policy_with_response_source_and_active_keys\s*\(/u,
  });
  const sharedBody = findFunctionBody(
    text.relayShared,
    'handle_provider_failure_with_response_code_and_active_keys',
    files.relayShared,
  );
  assertAnthropicPolicyBindingAndActionMatch(sharedBody);
}

assertAnthropicTypedError05Binding();

for (const token of [
  '"ProviderReqCompat06ProviderCompat"',
  '"provider_request_compat_error"',
  '"V3ProviderReqOutbound08WirePayload"',
  '"provider_request_wire_error"',
]) {
  requireText(text.responsesFailures, files.responsesFailures, token);
}
const responsesRelayRequestBody = findFunctionBody(
  text.responsesInner,
  'execute_v3_responses_relay_runtime_inner',
  files.responsesInner,
);
for (const forbidden of [
  'provider_compat_error_is_target_protocol_incompatible',
  'target_protocol_incompatible_candidates',
  'last_target_protocol_incompatible_error',
]) {
  if (responsesRelayRequestBody.includes(forbidden)) {
    failures.push(`${files.responsesInner}: ProviderReqCompat06ProviderCompat must not switch provider through ${forbidden}`);
  }
}
assertCallerInvokesCallee({
  step_id: 'v3-provider-action-gate-responses-policy-ingress',
  caller_symbol: 'handle_provider_failure_with_response_code_and_active_keys',
  caller_file: files.relayShared,
  callee_symbol: 'run_v3_relay_provider_failure_policy_with_response_source_and_active_keys',
  callee_file: files.policy,
});
for (const token of [
  'pub const V3_PROVIDER_ACTION_ISOLATED_DELAY_MS: u64 = 1_000;',
  'pub const V3_PROVIDER_ACTION_SUSTAINED_DELAY_MS: u64 = 5_000;',
  'pub fn process_shared() -> Self',
  'static SHARED: OnceLock<V3ProviderActionGate>',
  'pub(crate) struct V3ProviderActionPermit',
  'impl Drop for V3ProviderActionPermit',
  'self.gate.abandon_admission(&self.key, self.generation)',
  'waiter_queue: VecDeque<u64>',
  'state.admitted_generation.is_some()',
  'clear_admitted_generation',
  '(!self.admit_action || !exact_has_active_admission)',
  'record_failure_and_commit_terminal_projection',
  'pub async fn wait_for_recovery_ticket(',
  'pub fn abandon_admission(',
  'pub fn commit_terminal_admission(',
  'V3ProviderActionRecoveryTransition',
  'state.next_admission_at = now + Duration::from_millis(sustained_delay_ms());',
]) {
  requireText(text.gate, files.gate, token);
}
for (const token of [
  '!c.require_admission && has_admitted_generation',
  'let active_admission_owned = has_admitted_generation && !c.is_http_429;',
]) {
  requireText(text.gateFsm, files.gateFsm, token);
}
if (
  text.policy.includes('V3ProviderActionGate::process_shared()')
  || text.policyHealth.includes('V3ProviderActionGate::process_shared()')
) {
  failures.push(`${files.policy}: runtime must not revive V3ProviderActionGate::process_shared()`);
}
requireText(text.gate, files.gate, 'admitted_generation');
const recordProviderSuccessBody = findFunctionBody(
  text.gate,
  'V3ProviderActionGate::record_provider_success',
  files.gate,
);
if (
  !/key\.provider_scope\s*==\s*\*provider_scope/u
    .test(recordProviderSuccessBody)
) {
  failures.push(
    `${files.gate}: provider success may release only its exact provider scope`,
  );
}
for (const forbidden of [
  'wait_for_provider_action(',
  'wait_for_exact_provider_action(',
  'wait_for_matching_provider_action(',
  'admitted_action_scope',
  'group_has_active_admission',
  'active_sibling_lane_generation',
  'state.waiter_queue.len() > 1',
]) {
  if (text.gate.includes(forbidden)) {
    failures.push(`${files.gate}: retired cross-request coupling ${forbidden}`);
  }
}
for (const requiredDiagnostic of [
  'provider action gate state disappeared without an explicit transition',
  'provider action gate notification channel closed without an explicit transition',
]) {
  requireText(text.gate, files.gate, requiredDiagnostic);
}
if (
  /generation:\s*0,[\s\S]{0,180}?released_by_success:\s*true/u.test(text.gate)
) {
  failures.push(
    `${files.gate}: missing state or notification closure must not be wrapped as provider success`,
  );
}
if (
  text.gate.includes(
    'state.admitted_generation == Some(state.generation)\n                    && now >= state.next_admission_at',
  )
) {
  failures.push(
    `${files.gate}: admitted provider action must not expire from wall-clock time while its permit is owned`,
  );
}
if (
  !/ReleasedBySuccess\s*\(\s*V3ProviderActionRecoveryTicket\s*\)/u.test(text.gate)
) {
  failures.push(
    `${files.gate}: success-released recovery transition must carry the exact retained recovery ticket`,
  );
}

for (const token of [
  'pub struct V3Error05RecoveryAdmissionWitness',
  'pub enum V3Error05ExecutionAction',
  'ReevaluateTarget',
  'ProjectTerminal',
  'pub struct V3Error05TerminalDecision',
  'pub fn try_into_terminal',
  'terminal: V3Error05TerminalDecision',
]) {
  requireText(text.error, files.error, token);
}
requireOccurrenceCount(
  text.error,
  files.error,
  'terminal: V3Error05TerminalDecision',
  2,
);
if (
  !/pub\s+struct\s+V3Error05RecoveryAdmissionWitness\s*\{[^}]*\bgeneration:\s*u64,/u
    .test(text.error)
) {
  failures.push(
    `${files.error}: V3Error05RecoveryAdmissionWitness missing generation: u64`,
  );
}
for (const testName of [
  'classifier_failure_preserves_its_own_error01_stage_and_code',
  'route_plan_failure_preserves_its_own_error01_stage_and_code',
  'candidate_expansion_failure_preserves_its_own_error01_stage_and_code',
  'unavailable_candidate_is_exhaustion_not_runtime_failure',
  'target_resolution_failure_projects_itself_instead_of_prior_provider_429',
]) {
  assertRustTest(text.policyTests, files.policyTests, testName);
}
if (/pub\s+struct\s+V3Error05TerminalDecision\s*\{\s*pub/gu.test(text.error)) {
  failures.push(`${files.error}: terminal Error05 wrapper must not expose constructible fields`);
}
if (
  !/pub\s+fn\s+build_v3_error_06_client_projected_from_v3_error_05\s*\(\s*terminal:\s*V3Error05TerminalDecision,?\s*\)/u
    .test(text.error)
) {
  failures.push(
    `${files.error}: Error06 builder must accept only V3Error05TerminalDecision`,
  );
}

// e37891a: request paths are nonblocking. They may consume typed Error05
// actions, but must never re-acquire admission or wait for provider recovery.
for (const [name, source, rel] of [
  ['Direct', text.direct, files.direct],
  ['Responses Relay', `${text.responses}\n${text.relayShared}\n${text.requestFsm}`, `${files.responses} + ${files.relayShared}`],
  ['Relay Skeleton', `${text.relayCore}\n${text.relayShared}\n${text.requestFsm}`, `${files.relayCore} + ${files.relayShared}`],
]) {
  if (!source.includes('V3Error05ExecutionAction')) {
    failures.push(`${rel}: ${name} must consume typed Error05 actions`);
  }
  for (const forbidden of [
    'wait_for_error05_recovery',
    'pending_provider_action_recovery',
    'wait_for_selected_provider_action',
    'V3ProviderActionGateTerminalReevaluation',
  ]) {
    if (source.includes(forbidden)) {
      failures.push(`${rel}: ${name} must not wait or admit on the request path (${forbidden})`);
    }
  }
}
requireText(text.directSse, files.directSse, 'classify_v3_provider_sse_json_data(');
requireText(text.directSse, files.directSse, 'V3HubProviderWireProtocol::Responses,');
if (/event\s*==\s*["']response\./u.test(text.directSse)) {
  failures.push(
    `${files.directSse}: SSE event metadata must not be used as provider semantic source`,
  );
}
if (text.directHelpers.includes('wrap_direct_sse_stopless_control_stream')) {
  failures.push(`${files.directHelpers}: removed SSE stopless stream wrapper must not reappear`);
}
requireText(text.policy, files.policy, 'V3RelayProviderTargetResolution::Exhausted');
const relayFailurePolicy = findFunctionBody(
  text.policy,
  'run_v3_relay_provider_failure_policy_with_response_source_and_active_keys',
  files.policy,
);
const targetResolutionFailure = relayFailurePolicy.match(
  /Resolution\(Failed\(failure\)\)\s*=>\s*\{\s*resolution_failure\s*=\s*Some\(failure\);[\s\S]{0,700}?if let Some\(failure\) = resolution_failure\s*\{[\s\S]{0,200}?run_v3_error_02_to_05_decision_operators\(\s*failure\.projection,\s*failure\.source,/u,
);
if (!targetResolutionFailure) {
  failures.push(
    `${files.policy}: target-resolution source errors must not be swallowed as provider-pool exhaustion`,
  );
}
for (const token of [
  'V3ProviderActionRecoveryTicket',
  'V3ProviderActionRecoveryTransition',
  'wait_for_recovery_ticket',
  'recovery_ticket',
]) {
  requireText(text.gate, files.gate, token);
}
requireText(
  text.responses,
  files.responses,
  'classify_responses_sse_terminal_event(name)',
);
const terminalBody = findFunctionBody(
  text.terminal,
  'classify_responses_sse_terminal_event',
  files.terminal,
);
const terminalTable = /\bconst\s+TERMINALS\s*:[^;]*?=\s*&\[[\s\S]*?\]\s*;/u.exec(terminalBody);
if (!terminalTable || !/\btable_fsm::select\(\s*TERMINALS\s*,/u.test(terminalBody)) {
  failures.push(`${files.terminal}: Responses terminal classifier must select from TERMINALS via the shared table engine`);
} else {
  // The helper masks strings and comments. Read literal keys only at live row positions.
  const start = maskCommentsAndStrings(text.terminal).indexOf(terminalBody) + terminalTable.index;
  const rows = text.terminal.slice(start, start + terminalTable[0].length);
  const entries = [...rows.matchAll(/\(\s*"([^"]+)"\s*,\s*(?:Kind|V3UpstreamSseTerminalKind)::(\w+)\s*,?\s*\)/gu)]
    .filter((row) => terminalTable[0][row.index] === '(');
  const completed = entries.filter(([, key, kind]) => key === 'response.completed' || kind === 'Completed');
  if (completed.length !== 1 || completed[0][1] !== 'response.completed' || completed[0][2] !== 'Completed') {
    failures.push(`${files.terminal}: only response.completed may map to Completed, exactly once`);
  }
  if (entries.some(([, key]) => key === 'response.done' || key === 'response.requires_action')) {
    failures.push(`${files.terminal}: response.done/response.requires_action must not be Responses terminal rows`);
  }
}
requireText(text.responses, files.responses, 'Some(Terminal::Completed) => "completed"');
requireText(
  text.responsesCodec,
  files.responsesCodec,
  'V3UpstreamSseTerminalKind::Completed',
);
requireText(text.responsesCodec, files.responsesCodec, '| "response.done"');
requireText(
  `${text.providerSseJsonCodec}\n${text.providerResponsesEventClassification}`,
  `${files.providerSseJsonCodec} + ${files.providerResponsesEventClassification}`,
  'ResponsesProviderEventRule::TerminalCompleted',
);
for (const forbidden of [
  'Some("response.completed" | "response.done")',
  'Some("response.completed" | "response.done" | "response.requires_action")',
]) {
  if (text.responses.includes(forbidden) || text.responsesCodec.includes(forbidden)) {
    failures.push(
      `${files.responses} + ${files.responsesCodec}: provider response.done/response.requires_action must not satisfy the response.completed terminal contract`,
    );
  }
}
if (text.providerSseJsonCodec.includes('matches!(event_type, "response.completed" | "response.done")')) {
  failures.push(
    `${files.providerSseJsonCodec}: provider response.done must not satisfy the response.completed terminal contract`,
  );
}
requireText(
  text.v3DirectCore,
  files.v3DirectCore,
  'execute_v3_direct_runtime_kernel_core_resident',
);
requireText(
  text.directSse,
  files.directSse,
  'collect_direct_sse_attempt_after_terminal',
);
requireText(
  text.v3DirectCore,
  files.v3DirectCore,
  'V3AttemptSuccessReceipt::from_sealed_sse_attempt',
);
for (const forbidden of [
  'wrap_direct_sse_provider_handoff_stream',
  'execute_v3_responses_direct_runtime_kernel_core_with_handoff_budget',
]) {
  if (text.direct.includes(forbidden) || text.directSse.includes(forbidden)) {
    failures.push(`${files.direct} + ${files.directSse}: forbidden removed Direct lifecycle symbol ${forbidden}`);
  }
}
// openai_chat/gemini/anthropic 已收敛到统一 relay 骨架：request 失败语义（provider_request_failure /
// handle_provider_request_failure）在骨架内，由骨架统一持有。
{
  const source = text.relayCore;
  const rel = files.relayCore;
  requireText(source, rel, 'provider_request_failure');
  if (/build_provider_req_compat_06_from_v3_hub_req_outbound_07\(req07\)\?/u.test(source)) {
    failures.push(`${rel}: Relay Skeleton provider compat failure bypasses typed Error05`);
  }
}
for (const token of [
  'project_v3_client_disconnect',
  'last_candidate_terminal',
  'build_v3_relay_provider_error_05_decision',
  'terminal_projection_for',
  'provider_runtime_failure_stage',
]) {
  requireText(text.policy, files.policy, token);
}
// The action-gate failure entry is an inherent method of
// V3ProviderFailureRuntimeHealth. It used to be spliced into policy.rs by
// `include!`; the split into native modules moves the implementation into the
// policy-owned health submodule, so ownership is satisfied by either file.
if (
  !text.policy.includes('record_provider_action_failure') &&
  !text.policyHealth.includes('record_provider_action_failure')
) {
  failures.push(
    `${files.policy} and ${files.policyHealth}: missing record_provider_action_failure`,
  );
}
for (const forbidden of [
  'V3RelayProviderFailureDecision',
  'V3DirectProviderFailureDecision',
  'retry_delay_ms',
  'default_floor_delay_ms_for_retry',
  'V3_PROVIDER_FAILURE_BACKOFF_DELAY_MS',
  'target_local_reselect")',
]) {
  const production = [
    text.policy,
    text.direct,
    text.directHelpers,
    text.responses,
    text.openaiChat,
    text.anthropic,
    text.gemini,
  ].join('\n');
  if (production.includes(forbidden)) failures.push(`V3 provider action path contains forbidden legacy token ${forbidden}`);
}

const requiredGateTests = [
  'isolated_failure_blocks_one_action_for_at_least_one_second',
  'isolated_terminal_projection_commits_without_waiting_for_provider_action_admission',
  'terminal_projection_advances_an_active_exact_key_and_preserves_its_permit',
  'unrelated_success_cannot_delay_a_terminal_projection',
  'process_shared_handles_observe_the_same_cross_request_generation',
  'terminal_transition_wakes_old_waiter_for_reselection_then_serializes_next_generation',
  'admitted_action_requires_explicit_drop_before_replacement_generation',
  'unrelated_same_group_provider_success_cannot_release_an_owned_action_permit',
  'fifo_waiter_cancellation_removes_only_its_ticket',
  'success_released_recovery_reenters_the_retained_five_second_generation',
];
for (const testName of requiredGateTests) {
  assertRustTest(text.gateTests, files.gateTests, testName);
}
for (const testName of [
  'non429_failure_does_not_escalate_another_identity_in_the_same_session',
  'admitted_identity_cannot_occupy_another_identity_in_the_same_session',
  'terminal_identity_cannot_supersede_another_identity_in_the_same_session',
  'p5_ws2_failed_request_backoff_does_not_block_another_session',
  'session_b_success_does_not_clear_or_release_session_a_lane',
]) {
  assertRustTest(text.sessionGateTests, files.sessionGateTests, testName);
}
for (const token of [
  'sse_provider_attempt_is_not_committed_before_provider_terminal',
  'sse_done_before_terminal_fails_and_terminal_without_done_succeeds',
  'terminal_sse_attempt_commits_after_eof_and_releases_a_fresh_request',
]) {
  assertRustTest(text.openaiChatTests, files.openaiChatTests, token);
}
for (const testName of [
  'sse_client_disconnect_is_health_neutral_and_never_enters_action_wait',
  'malformed_then_terminal_sse_keeps_fresh_request_immediate',
]) {
  assertRustTest(text.geminiTests, files.geminiTests, testName);
}
assertRustTest(
  text.openaiChatTests,
  files.openaiChatTests,
  'provider_error_enters_error01_06_without_success_projection',
);
assertRustTest(
  text.geminiTests,
  files.geminiTests,
  'final_provider_error_stays_health_neutral_and_terminal',
);
assertRustTest(
  text.responsesRelayTests,
  files.responsesRelayTests,
  'responses_relay_terminal_missing_fails_explicitly_but_fresh_request_bypasses_recovery',
);
assertRustTest(
  text.responsesRelayTests,
  files.responsesRelayTests,
  'responses_relay_content_filter_incomplete_preserves_output_without_reselect',
);
for (const token of [
  'provider_sse_done_without_completed_is_terminal_missing',
  'provider_sse_requires_action_without_completed_is_terminal_missing',
]) {
  assertRustTest(text.responsesRelayUnitTests, files.responsesRelayUnitTests, token);
}
for (const token of [
  'malformed_sse_attempt_never_commits_partial_bytes_and_fresh_request_remains_independent',
  'failed_terminal_sse_attempt_never_commits_partial_bytes_and_exhausts_to_error06',
  'terminal_sse_success_seals_replay_without_blocking_a_fresh_request',
]) {
  assertRustTest(text.directSseTests, files.directSseTests, token);
}
assertRustTest(
  text.directTests,
  files.directTests,
  'direct_client_disconnect_is_health_neutral_and_never_enters_action_wait',
);
assertRustTest(
  text.directUnitTests,
  files.directUnitTests,
  'normal_direct_request_does_not_consume_unrelated_provider_failure_gate',
);
assertRustTest(
  text.protocolModeLockTests,
  files.protocolModeLockTests,
  'direct_generic_provider_http_400_exhaustion_records_exact_identity_without_wait',
);
requireText(
  text.directHelpers,
  files.directHelpers,
  'if matches!(source.source_kind, V3ErrorSourceKind::ClientDisconnect)',
);
requireText(
  text.directExactPinTests,
  files.directExactPinTests,
  'previous_response_id_is_rejected_without_router_or_provider_reentry',
);
for (const token of [
  'provider_failure_with_route_capacity_is_typed_nonterminal_error05',
  'provider_failure_never_uses_same_provider_budget',
  'provider_failure_projects_only_with_route_and_default_exhaustion_proof',
]) {
  assertRustTest(text.errorTests, files.errorTests, token);
}
requireText(
  text.error,
  files.error,
  'provider failure projection requires caller-owned route/default availability proof',
);
for (const token of [
  'direct_sse_console_closeout_uses_runtime_stream_observation_for_usage_and_finish',
  'io_sse_body_internal_error_aborts_instead_of_emitting_599',
]) {
  requireText(text.serverTests, files.serverTests, token);
}
requireText(
  text.serverConsole,
  files.serverConsole,
  'emit_v3_post_commit_sse_source_console_line_for_context',
);
requireText(text.server, files.server, 'io::Error::other');

const functionMap = parseYaml(files.functionMap);
const resourceMap = parseYaml(files.resourceMap);
const mainlineMap = parseYaml(files.mainlineMap);
const verificationMap = parseYaml(files.verificationMap);
const manifest = parseYaml(files.manifest);

verifyEdgeContract({
  mapDoc: mainlineMap,
  manifestDoc: manifest,
  chainId: 'v3.provider_action_gate.mainline',
  requiredEdges: requiredV3Edges,
  mapRel: files.mainlineMap,
  manifestRel: files.manifest,
  v3: true,
});
const requiredV3Nodes = [...new Set(
  requiredV3Edges.flatMap((edge) => [edge.from_node, edge.to_node]),
)];
assertExactStrings(
  asArray(manifest?.nodes).map((node) => node?.node_id),
  requiredV3Nodes,
  `${files.manifest}: nodes`,
);
for (const [nodeId, owner] of [
  ['ProviderReqCompat06ProviderCompat', 'routecodex-v3-runtime'],
  ['V3ProviderReqOutbound08WirePayload', 'routecodex-v3-runtime'],
  ['V3Error01SourceRaised', 'routecodex-v3-error'],
  ['V3Error05ExecutionDecision', 'routecodex-v3-error'],
  ['V3ProviderActionGateTerminalCommitted', 'routecodex-v3-runtime'],
  ['V3ProviderActionSuccessObserved', 'routecodex-v3-runtime'],
  ['V3ProviderActionFailureObserved', 'routecodex-v3-runtime'],
  ['V3AnthropicRelayRuntime', 'routecodex-v3-runtime'],
  ['V3RelayCore', 'routecodex-v3-runtime'],
  ['V3ProviderActionSuccessRecorded', 'routecodex-v3-runtime'],
  ['V3ProviderActionFailureRecorded', 'routecodex-v3-runtime'],
  ['V3ProviderRespInbound01Raw', 'routecodex-v3-runtime'],
  ['V3ProviderResponsesEventCodec', 'routecodex-v3-runtime'],
  ['V3ProviderResponsesTerminalOrFailureObserved', 'routecodex-v3-runtime'],
]) {
  const node = asArray(manifest?.nodes).find((row) => row?.node_id === nodeId);
  if (node?.owner !== owner) {
    failures.push(`${files.manifest}: ${nodeId} owner must be ${owner}`);
  }
}
assertExactStrings(
  manifest?.resources,
  ['v3.error.execution_decision', 'v3.error.provider_action_gate', 'v3.provider.health_state'],
  `${files.manifest}: resources`,
);
assertExactStrings(
  manifest?.return_path,
  [
    'V3ProviderActionGateTerminalCommitted',
    'V3ProviderActionSuccessRecorded',
    'V3ProviderActionFailureRecorded',
  ],
  `${files.manifest}: return_path`,
);

const feature = asArray(functionMap.features).find((row) => row?.feature_id === 'v3.provider_action_gate');
const verification = asArray(verificationMap.features).find(
  (row) => row?.feature_id === 'v3.provider_action_gate',
);
const resource = asArray(resourceMap.resources).find(
  (row) => row?.resource_id === 'v3.error.provider_action_gate',
);
const v3Chain = asArray(mainlineMap.chains).find(
  (row) => row?.chain_id === 'v3.provider_action_gate.mainline',
);
if (feature?.status !== 'background_observation_only' || feature?.runtime_status !== 'source_active_live_verification_required') {
  failures.push(`${files.functionMap}: v3.provider_action_gate must remain background observation only with live verification explicit`);
}
if (
  feature?.owner_crate !== 'routecodex-v3-runtime'
  || feature?.owner_file !== files.gate
) {
  failures.push(`${files.functionMap}: v3.provider_action_gate owner must remain routecodex-v3-runtime`);
}
assertExactStrings(
  feature?.mainline_bindings,
  requiredV3Edges.map((edge) => edge.step_id),
  `${files.functionMap}: v3.provider_action_gate.mainline_bindings`,
);
assertIncludes(
  feature?.resource_bindings,
  ['v3.error.execution_decision', 'v3.error.provider_action_gate', 'v3.provider.health_state'],
  `${files.functionMap}: v3.provider_action_gate.resource_bindings`,
);
if (verification?.status !== 'background_observation_only') {
  failures.push(`${files.verificationMap}: v3.provider_action_gate must remain background observation only`);
}
assertExactStrings(
  verification?.mainline_bindings,
  requiredV3Edges.map((edge) => edge.step_id),
  `${files.verificationMap}: v3.provider_action_gate.mainline_bindings`,
);
assertIncludes(
  verification?.required_positive,
  [
    'Responses Relay provider-bound request compatibility and wire encoding failures enter the shared provider failure policy and typed Error05 action lane before retry or reselect.',
  ],
  `${files.verificationMap}: v3.provider_action_gate.required_positive`,
);
assertIncludes(
  verification?.contract,
  [files.manifest, files.resourceMap, files.functionMap, files.mainlineMap, files.wiki],
  `${files.verificationMap}: v3.provider_action_gate.contract`,
);
if (resource?.binding_status !== 'anchored') {
  failures.push(`${files.resourceMap}: V3 provider action gate resource must be anchored`);
}
if (
  resource?.resource_kind !== 'process_local_background_observation'
  || resource?.owner_crate !== 'routecodex-v3-runtime'
  || resource?.owner_node !== 'V3ProviderActionFailureRecorded'
  || resource?.lifecycle !== 'v3.provider_action_gate.mainline'
  || v3Chain?.owner_feature_id !== 'v3.provider_action_gate'
  || manifest?.lifecycle_id !== 'v3.provider_action_gate.mainline'
  || manifest?.owner_feature !== 'v3.provider_action_gate'
) {
  failures.push(
    `${files.resourceMap} + ${files.mainlineMap} + ${files.manifest}: V3 lifecycle/chain/owner binding drift`,
  );
}
if (
  manifest?.downstream_projection?.owner_crate !== 'routecodex-v3-error'
  || manifest?.downstream_projection?.input_node !== 'V3Error05ExecutionDecision'
  || manifest?.downstream_projection?.output_node !== 'V3Error06ClientProjected'
  || manifest?.downstream_projection?.provider_action_gate_witness !== 'none'
) {
  failures.push(`${files.manifest}: downstream Error06 projection must remain routecodex-v3-error owned with no gate witness`);
}
assertIncludes(
  resource?.allowed_writers,
  [
    'V3ProviderFailureRuntimeHealth::defer_provider_health_action',
    'V3ProviderActionGate::commit_terminal_admission',
    'V3ProviderActionGate::record_failure_and_commit_terminal_projection',
  ],
  `${files.resourceMap}: v3.error.provider_action_gate.allowed_writers`,
);
if (Object.hasOwn(manifest, 'admission_permit') || Object.hasOwn(manifest, 'admission_lease')) {
  failures.push(`${files.manifest}: request-path admission contracts must be physically removed`);
}
if (manifest?.request_independence?.request_path_admission_or_wait !== 'forbidden') {
  failures.push(`${files.manifest}: request-path admission and wait must stay forbidden`);
}
assertIncludes(
  resource?.required_gates,
  [
    'npm run verify:v3-provider-action-gate',
    'npm run test:v3-provider-action-gate-red-fixtures',
    'npm run verify:v3-resource-map',
  ],
  `${files.resourceMap}: v3.error.provider_action_gate.required_gates`,
);
if (manifest.status !== 'background_observation_only') {
  failures.push('provider action gate V3 manifest must remain background observation only');
}
const v3WikiMermaid = extractSingleMermaidBlock(text.wiki, files.wiki);
assertExactStrings(
  extractWikiStepIds(v3WikiMermaid, 'v3-provider-action-gate-'),
  requiredV3Edges.map((edge) => edge.step_id),
  `${files.wiki}: machine edge IDs`,
);
for (const [stepId, fromAlias, toAlias] of [
  ['v3-provider-action-gate-01', 'Compat', 'E05'],
  ['v3-provider-action-gate-02', 'Wire', 'E05'],
  ['v3-provider-action-gate-05', 'E05', 'E06'],
  ['v3-provider-action-gate-06', 'E05', 'TerminalCommit'],
  ['v3-provider-action-gate-14', 'E01', 'E05'],
  ['v3-provider-action-gate-15', 'E01', 'E05'],
  ['v3-provider-action-gate-16', 'E01', 'E05'],
  ['v3-provider-action-gate-33', 'ProviderRaw', 'SuccessObserved'],
  ['v3-provider-action-gate-34', 'SuccessObserved', 'SuccessRecorded'],
  ['v3-provider-action-gate-36', 'FailureObserved', 'FailureRecorded'],
  ['v3-provider-action-gate-37', 'ProviderRaw', 'SuccessObserved'],
  ['v3-provider-action-gate-38', 'SuccessObserved', 'SuccessRecorded'],
  ['v3-provider-action-gate-46', 'AnthropicRelay', 'RelayCore'],
  ['v3-provider-action-gate-48', 'ProviderRaw', 'ProviderCodec'],
  ['v3-provider-action-gate-49', 'ProviderCodec', 'ProviderOutcome'],
  ['v3-provider-action-gate-50', 'ProviderRaw', 'ProviderCodec'],
  ['v3-provider-action-gate-51', 'ProviderCodec', 'ProviderOutcome'],
]) {
  assertWikiEdge(v3WikiMermaid, files.wiki, stepId, fromAlias, toAlias);
}
if (/^\s*TerminalCommit\s*-->/mu.test(v3WikiMermaid)) {
  failures.push(`${files.wiki}: terminal commit cannot claim a downstream machine edge`);
}

let packageJson = {};
try {
  packageJson = JSON.parse(text.packageJson);
} catch (error) {
  failures.push(`package.json: JSON parse failed: ${error.message}`);
}
const commands = {
  'test:v3-provider-action-gate': 'CARGO_NET_OFFLINE=true node scripts/run-v3-cargo-test.mjs -p routecodex-v3-error && CARGO_NET_OFFLINE=true node scripts/run-v3-cargo-test.mjs -p routecodex-v3-runtime --test provider_action_gate_contract -- --test-threads=1 --nocapture',
  'verify:v3-provider-action-gate': 'node scripts/architecture/verify-v3-provider-action-gate.mjs',
  'test:v3-provider-action-gate-red-fixtures': 'node scripts/tests/v3-provider-action-gate-red-fixtures.mjs',
};
for (const [name, command] of Object.entries(commands)) {
  if (packageJson.scripts?.[name] !== command) failures.push(`package.json: script ${name} must equal ${command}`);
}
for (const scriptName of ['verify:v3-architecture-docs', 'build:v3-cli']) {
if (!String(packageJson.scripts?.[scriptName] || '').includes('npm run verify:v3-provider-action-gate')) {
    failures.push(`package.json: ${scriptName} must run npm run verify:v3-provider-action-gate`);
  }
}
requireText(text.workflow, files.workflow, 'npm --prefix v3 run verify:ci');

if (failures.length) {
  console.error('[verify:v3-provider-action-gate] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log('[verify:v3-provider-action-gate] ok');
console.log(`- V3 required machine edges: ${requiredV3Edges.length}`);
console.log('- every declared symbol exists and every caller body invokes its declared callee');
console.log('- V3 map-manifest endpoints, status, symbols, files, and owner bindings are synchronized');
