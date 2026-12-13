import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import YAML from 'yaml';

const root = process.env.ROUTECODEX_V3_SOURCE_ROOT
  ? path.resolve(process.env.ROUTECODEX_V3_SOURCE_ROOT)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const failures = [];
const fail = (message) => failures.push(message);
const array = (value) => Array.isArray(value) ? value : [];
const yaml = (file) => {
  try { return YAML.parse(fs.readFileSync(path.join(root, file), 'utf8')) ?? {}; }
  catch (error) { fail(`${file}: cannot read/parse: ${error.message}`); return {}; }
};
const resourceMap = yaml('docs/architecture/v3-resource-operation-map.yml');
const functionMap = yaml('docs/architecture/v3-function-map.yml');
const mainlineMap = yaml('docs/architecture/v3-mainline-call-map.yml');
const verificationMap = yaml('docs/architecture/v3-verification-map.yml');
if (resourceMap.version !== 2) fail('v3-resource-operation-map.yml: version must be 2');
if (functionMap.version !== 1) fail('v3-function-map.yml: version must be 1');
if (mainlineMap.version !== 2) fail('v3-mainline-call-map.yml: version must be 2');
if (verificationMap.version !== 2) fail('v3-verification-map.yml: version must be 2');

// These are declared payload permissions, not assertions about prose or Rust
// expression spelling. Actual runtime behavior is covered by its consumers.
const clientBodyProjectionResources = new Set([
  'v3.response.client_payload', 'v3.models.capability_catalog',
]);
const resourceIds = new Set();
for (const [index, resource] of array(resourceMap.resources).entries()) {
  const where = `resource[${index}]`;
  if (!resource?.resource_id?.startsWith('v3.')) fail(`${where}: invalid resource_id`);
  if (resourceIds.has(resource.resource_id)) fail(`${where}: duplicate ${resource.resource_id}`);
  resourceIds.add(resource.resource_id);
  for (const field of ['resource_kind', 'lifecycle', 'owner_crate', 'owner_node', 'binding_status']) {
    if (typeof resource[field] !== 'string' || !resource[field]) fail(`${where}: missing ${field}`);
  }
  for (const field of ['identity', 'allowed_writers', 'allowed_readers', 'forbidden_writers']) {
    if (!Array.isArray(resource[field]) || resource[field].length === 0) fail(`${where}: missing ${field}`);
  }
  if (!['normal_payload', 'provider_wire', 'transport'].includes(resource.resource_kind)
      && resource.may_enter_provider_body !== false) fail(`${where}: control resource may enter provider body`);
  if (!clientBodyProjectionResources.has(resource.resource_id) && resource.may_enter_client_body === true) {
    fail(`${where}: unexpected client body permission`);
  }
}

const chains = array(mainlineMap.chains);
for (const chainId of [
  'v3.config.compile', 'v3.responses_direct.required_mainline',
  'v3.hub_pipeline.v1.request', 'v3.hub_pipeline.v1.response',
]) {
  if (!chains.some((chain) => chain.chain_id === chainId)) fail(`mainline: missing chain ${chainId}`);
}
const allEdges = chains.flatMap((chain) => array(chain.edges));
if (allEdges.some((edge) => edge.from_node === 'V3Target10ConcreteProviderSelected'
    && edge.to_node === 'V3ResponsesDirect11Policy')) {
  fail('mainline: forbidden Responses Direct shortcut; V3Execution11ProtocolDecision owns the decision edge');
}
const hubV1EdgePairs = new Map([
  ['v3-hub-req-01', ['V3HubReqInbound01ClientRaw', 'V3HubReqInbound02Normalized']],
  ['v3-hub-req-02', ['V3HubReqInbound02Normalized', 'V3HubReqChatProcess04Governed']],
  ['v3-hub-req-03', ['V3HubReqChatProcess04Governed', 'V3HubReqExecution05Planned']],
  ['v3-hub-req-04', ['V3HubReqExecution05Planned', 'V3HubReqTarget06Resolved']],
  ['v3-hub-req-05', ['V3HubReqTarget06Resolved', 'V3HubReqOutbound07ProviderSemantic']],
  ['v3-hub-req-06', ['V3HubReqOutbound07ProviderSemantic', 'ProviderReqCompat06ProviderCompat']],
  ['v3-hub-req-07', ['ProviderReqCompat06ProviderCompat', 'V3ProviderReqOutbound08WirePayload']],
  ['v3-hub-req-08', ['V3ProviderReqOutbound08WirePayload', 'V3ProviderReqOutbound09TransportRequest']],
  ['v3-hub-resp-01', ['V3ProviderRespInbound01Raw', 'ProviderRespCompat02ProviderCompat']],
  ['v3-hub-resp-02', ['ProviderRespCompat02ProviderCompat', 'V3HubRespInbound02Normalized']],
  ['v3-hub-resp-03', ['V3HubRespInbound02Normalized', 'V3HubRespChatProcess03Governed']],
  ['v3-hub-resp-04', ['V3HubRespChatProcess03Governed', 'V3HubRespOutbound05ClientSemantic']],
  ['v3-hub-resp-05', ['V3HubRespOutbound05ClientSemantic', 'V3ServerRespOutbound06ClientFrame']],
]);
for (const [stepId, [fromNode, toNode]] of hubV1EdgePairs) {
  const edge = allEdges.find((candidate) => candidate.step_id === stepId);
  if (!edge) fail(`mainline: missing Hub v1 edge ${stepId}`);
  else if (edge.from_node !== fromNode || edge.to_node !== toNode) {
    fail(`mainline: ${stepId} must remain adjacent ${fromNode} -> ${toNode}`);
  }
}
for (const [index, edge] of allEdges.entries()) {
  const where = `edge[${index}]`;
  if (!edge.step_id || !edge.from_node || !edge.to_node || !edge.owner_feature_id) fail(`${where}: incomplete identity`);
  if (!['anchored', 'runtime_bound', 'binding_pending', 'as_is_bound', 'obsolete'].includes(edge.status)) fail(`${where}: invalid status ${edge.status}`);
  for (const field of ['consumes', 'produces', 'side_channel_reads', 'side_channel_writes']) {
    for (const resourceId of array(edge.resource_flow?.[field])) {
      if (!resourceIds.has(resourceId)) fail(`${where}: undeclared resource ${resourceId}`);
    }
  }
}

for (const featureId of [
  'v3.hub_relay_request_semantics', 'v3.hub_relay_response_semantics',
  'v3.hub_relay_runtime_resources_hooks', 'v3.hub_relay_gate_review_surface',
]) {
  const functionFeature = array(functionMap.features).find((entry) => entry.feature_id === featureId);
  const verificationFeature = array(verificationMap.features).find((entry) => entry.feature_id === featureId);
  if (!functionFeature) {
    fail(`Relay worker map: function map missing ${featureId}`);
    continue;
  }
  if (!verificationFeature) fail(`Relay worker map: verification map missing ${featureId}`);
  for (const field of ['resource_bindings', 'mainline_bindings', 'allowed_paths', 'forbidden_paths']) {
    if (array(functionFeature[field]).length === 0) fail(`Relay worker map: ${featureId} missing ${field}`);
  }
  for (const resourceId of array(functionFeature.resource_bindings)) {
    if (!resourceIds.has(resourceId)) fail(`Relay worker map: ${featureId} binds undeclared resource ${resourceId}`);
  }
  for (const stepId of array(functionFeature.mainline_bindings)) {
    if (!allEdges.some((edge) => edge.step_id === stepId)) {
      fail(`Relay worker map: ${featureId} binds missing mainline step ${stepId}`);
    }
  }
}
// Only these features have executable gate contracts here. Other historical
// rows include prose obligations which are never interpreted as commands.
const tableId = 'v3.protocol_tables';
const routerId = 'v3.virtual_router_target_interpreter';
const runnerId = 'v3.unified_operation_runner_design';
const cancelId = 'v3.client_sse_head_commit';
const scripts = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).scripts;
const feature = (map, id) => array(map.features).find((row) => row.feature_id === id);
const supported = [
  /^cargo test (?:--locked )?--manifest-path v3\/Cargo\.toml -p /,
  /^node v3\/scripts\/run-v3-cargo-test\.mjs -p /,
  /^git diff --check$/,
];
for (const [label, map] of [['function', functionMap], ['verification', verificationMap]]) {
  for (const row of array(map.features)) {
    const gates = row.required_gates;
    if (gates !== undefined && !Array.isArray(gates)) fail(`${label} ${row.feature_id}: required_gates must be an array`);
    for (const [i, gate] of array(gates).entries()) {
      const where = `${label} ${row.feature_id} required_gates[${i}]`;
      if (typeof gate !== 'string' || !gate.trim()) {
        fail(`${where} must be a nonempty string`);
      } else if ([tableId, routerId, runnerId, cancelId].includes(row.feature_id)) {
        const npm = /^npm run ([\w:-]+)$/.exec(gate);
        if (!(npm && Object.hasOwn(scripts, npm[1])) && !supported.some((pattern) => pattern.test(gate))) {
          fail(`${where}: unsupported gate executor: ${gate}`);
        }
      }
    }
  }
  const owner = feature(map, tableId);
  if (!owner) fail(`${label} map missing ${tableId}`);
  const paths = ['v3/crates/routecodex-v3-protocols/src/protocol_tables.rs', 'v3/crates/routecodex-v3-runtime/tables'];
  for (const field of map === functionMap ? ['owner_files', 'allowed_paths', 'owner_crates'] : ['owner_modules']) {
    const expected = field === 'owner_crates' ? paths.map((p) => p.split('/')[2]) : paths;
    for (const item of expected) {
      if (!array(owner?.[field]).includes(item)) fail(`${label} ${tableId}: ${field} missing ${item}`);
    }
  }
  for (const [id, gate] of [
    [tableId, 'cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-protocols --lib protocol_tables'],
    [routerId, 'cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-runtime --lib nodes::tests:: -- --nocapture'],
    [routerId, 'cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-target --lib tests::context_admission_estimate_is_advisory_ordering -- --exact --nocapture'],
  ]) {
    if (!array(feature(map, id)?.required_gates).includes(gate)) fail(`${label} ${id}: missing ${gate}`);
  }
}

const runner = feature(verificationMap, runnerId);
const matrix = 'v3/scripts/tests/v3-protocol-live-mock-matrix.mjs';
const manifest = 'v3/fixtures/protocol-live-mock-matrix/manifest.json';
const cases = JSON.parse(fs.readFileSync(path.join(root, manifest), 'utf8')).cases;
if (!array(runner?.required_gates).includes('npm run run:v3-protocol-live-mock-matrix')
    || scripts['run:v3-protocol-live-mock-matrix'] !== `node ${matrix}`) fail(`${runnerId}: missing installed matrix gate`);
for (const [scenario, id] of [
  ['provider_http_exhaustion', 'provider-error-exhaustion'],
  ['provider_stream_cut_recovery', 'provider-fault-stream-cut'],
]) {
  const evidence = array(runner?.behavior_evidence).find((row) => row.case === scenario);
  if (evidence?.level !== 'installed_consumer' || evidence.matrix !== matrix || evidence.manifest !== manifest
      || evidence.fixtures?.length !== 1 || evidence.fixtures[0] !== id || !array(cases).includes(id)) {
    fail(`${scenario}: missing installed_consumer fixture ${id}`);
  }
}

// One required anchor per branch keeps deletion of a binding observable.
const bindings = [
  [tableId, 'protocol_tables', 'whitebox', ['protocol_tables::tests::all_tables_load']],
  [routerId, 'routing_facts', 'whitebox', ['nodes::tests::estimated_turns_ignore_tool_results_and_only_use_the_protocol_history']],
  [routerId, 'context_admission', 'whitebox', ['tests::context_admission_estimate_is_advisory_ordering']],
  [cancelId, 'client_cancel_terminal_public', 'public_blackbox', [
    'client_cancel_terminal_public::client_cancel_before_business_records_one_cancel_and_session_recovers',
    'client_cancel_terminal_public::normal_completion_body_drop_does_not_add_cancel',
  ]],
  [runnerId, 'tool_roundtrip', 'public_blackbox', ['t09_four_protocol_tool_roundtrip_public::four_protocol_tool_roundtrip_preserves_identity_arguments_and_paired_history']],
  [runnerId, 'provider_stream_cut_exhaustion', 'public_blackbox', ['no_response_adjudication_blackbox::chat_sse_provider_stream_cut_exhaustion_public']],
];
for (const [id, node, level, tests] of bindings) {
  const row = feature(verificationMap, id);
  const binding = array(row?.candidate_test_bindings).find((entry) => entry.node === node);
  if (binding?.level !== level || !tests.every((name) => array(binding.tests).includes(name))) {
    fail(`${id}: missing ${node} ${level} binding for ${tests.join(', ')}`);
  }
  if (level === 'whitebox') {
    const module = tests[0].split('::')[0];
    if (!array(row?.required_gates).some((gate) => typeof gate === 'string'
      && gate.includes(` -p ${binding?.cargo_package} --lib ${module}`))) {
      fail(`${id}: missing Cargo package binding for ${module}`);
    }
    continue;
  }
  if (binding?.cargo_package !== 'routecodex-v3-server') fail(`${id}: wrong Server package for ${node}`);
  const [target, test] = tests[0].split('::');
  const selector = `-p routecodex-v3-server --test ${target}`;
  const selected = array(row?.required_gates).some((gate) => {
    if (typeof gate !== 'string') return false;
    const [command, options] = gate.split(' -- ');
    if (!options || !options.split(' ').every((arg) => ['--exact', '--nocapture', '--test-threads=1'].includes(arg))) return false;
    return command.endsWith(' ' + selector)
      || (tests.length === 1 && command.endsWith(` ${selector} ${test}`) && options.split(' ').includes('--exact'));
  });
  if (!selected || !fs.existsSync(path.join(root, 'v3/crates/routecodex-v3-server/tests', target + '.rs'))) {
    fail(`${id}: missing Server target or selector ${target}`);
  }
}

export function cargoReportFailure(report, tests, scoped = false) {
  const summaries = report.match(/^test result: .+$/gm) ?? [];
  if (!summaries.length || (!scoped && summaries.length !== 1)) return 'missing libtest result or multiple targets';
  let count = 0;
  for (const summary of summaries) {
    const result = /^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored\b/.exec(summary);
    if (!result) return 'failed or invalid libtest result';
    if (!scoped && Number(result[2])) return 'ignored tests';
    count += Number(result[1]);
  }
  if (!count) return 'zero tests';
  // Cargo lists artifacts on stdout and executions on stderr. Join by the
  // executable actually run, regardless of the order the two streams arrived.
  const artifacts = new Map();
  if (scoped) {
    for (const [, json] of report.matchAll(/^\[cargo-test-target\] (.+)$/gm)) {
      const { manifest, target, executable } = JSON.parse(json);
      const identity = target === null ? manifest : `${manifest}::${target}`;
      if (artifacts.has(executable) && artifacts.get(executable) !== identity) {
        return `ambiguous Cargo target for ${executable}`;
      }
      artifacts.set(executable, identity);
    }
  }
  const passed = new Set();
  let pending;
  let target;
  for (const line of report.slice(0, report.lastIndexOf('test result:')).split(/\r?\n/u)) {
    // libtest emits bare function names. Keep the Cargo target that owns each pass.
    if (/^\s*(?:Running |Doc-tests |test result:)/u.test(line)) {
      pending = undefined;
      const running = /^\s*Running .*?\((.+)\)$/u.exec(line);
      target = running && artifacts.get(path.basename(running[1]));
      continue;
    }
    const match = /^test (\S+) \.\.\. (.*)$/u.exec(line);
    if (match) pending = match[1];
    // Serial --nocapture inserts the test's output before its own "ok".
    if (pending && (match?.[2] === 'ok' || (!scoped && line === 'ok'))) {
      if (!scoped) passed.add(pending);
      else if (target) passed.add(`${target}::${pending}`);
      pending = undefined;
    }
  }
  for (const test of tests) if (!passed.has(test)) return `missing pass for ${test}`;
  return null;
}

// The installation job supplies the same -p/--workspace plan it passed to Cargo.
// Reconcile the mapped tests against that one run, including all selected targets.
const [flag, node, file] = process.argv.slice(2);
if (flag === '--cargo-report' || flag === '--cargo-scope') {
  const scoped = flag === '--cargo-scope';
  const args = (node ?? '').split(/\s+/);
  const tests = [];
  if (!scoped && !bindings.some((entry) => entry[1] === node)) fail(`unknown Cargo binding ${node}`);
  if (scoped && !args.includes('--workspace') && !args.includes('-p')) fail('missing Cargo package selection');
  for (const [id, key, level] of bindings) {
    const entry = array(feature(verificationMap, id)?.candidate_test_bindings).find((row) => row.node === key);
    if (!entry) continue;
    if (scoped) {
      const pkg = entry.cargo_package;
      if (!args.includes('--workspace') && !args.some((arg, i) => arg === '-p' && args[i + 1] === pkg)) continue;
    } else if (key !== node) continue;
    for (const name of array(entry.tests)) {
      if (scoped) tests.push(`crates/${entry.cargo_package}/Cargo.toml::${name}`);
      else tests.push(level === 'public_blackbox' ? name.split('::').slice(1).join('::') : name);
    }
  }
  if (!file || !fs.existsSync(file)) fail(`${node}: missing Cargo report`);
  else {
    const reason = cargoReportFailure(fs.readFileSync(file, 'utf8'), tests, scoped);
    if (reason) fail(`${node}: ${reason}`);
    else console.log(`[cargo-evidence] ${node}: ${tests.join(', ')}`);
  }
}
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (failures.length) {
    console.error('[verify:v3-architecture-docs] failed');
    for (const failure of failures) console.error(`- ${failure}`);
    process.exit(1);
  }
  console.log(`[verify:v3-architecture-docs] ok (${resourceIds.size} resources, ${allEdges.length} edges)`);
}
