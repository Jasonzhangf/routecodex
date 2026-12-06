#!/usr/bin/env node
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const repoRoot = process.cwd();
const verifier = resolve(
  repoRoot,
  'v3/scripts/architecture/verify-v3-anthropic-relay-protocol-hooks.mjs',
);
const source = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_hooks.rs';
const closeout = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime/response_closeout.rs';
const codec = 'v3/crates/routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs';
const tests = 'v3/crates/routecodex-v3-runtime/tests/hub_anthropic_relay_protocol_hooks.rs';
const fixtures = [
  [
    'request static callback removed',
    source,
    'run_v3_anthropic_relay_runtime_req_inbound',
    'removed_v3_anthropic_relay_runtime_req_inbound',
    /missing run_v3_anthropic_relay_runtime_req_inbound/,
  ],
  [
    'production response graph call removed',
    closeout,
    'let client_response = crate::hub_v1::relay_runtime_core::run_v3_relay_response_json_graph(',
    'let client_response = bypassed_response_graph(',
    /missing let client_response = crate::hub_v1::relay_runtime_core::run_v3_relay_response_json_graph/,
  ],
  [
    'client side-channel validator removed',
    codec,
    '    validate_v3_anthropic_hub_response_payload_for_client_projection(',
    '    unchecked_client_projection_payload(',
    /missing\s+validate_v3_anthropic_hub_response_payload_for_client_projection/,
  ],
  [
    'request inbound normalization bypassed',
    source,
    'build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)',
    'bypassed_request_normalization(raw)',
    /missing build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01\(raw\)/,
  ],
  [
    'entry protocol guard inverted',
    source,
    'entry_protocol != V3HubEntryProtocol::Anthropic',
    'entry_protocol == V3HubEntryProtocol::Anthropic',
    /missing entry_protocol != V3HubEntryProtocol::Anthropic/,
  ],
  [
    'production response graph output discarded',
    closeout,
    'Ok((client_response, V3RuntimeStreamObservation::default()))',
    'Ok((Value::Null, V3RuntimeStreamObservation::default()))',
    /missing Ok\(\(client_response/,
  ],
  [
    'side-channel negative coverage removed',
    tests,
    '"metadata_center"',
    '"metadata_removed"',
    /missing metadata_center/,
  ],
  [
    'wrong protocol negative coverage removed',
    tests,
    'V3HubEntryProtocol::Responses,',
    'V3HubEntryProtocol::Anthropic,',
    /missing V3HubEntryProtocol::Responses/,
  ],
];

const failures = [];
for (const [name, relative, from, to, diagnostic] of fixtures) {
  const root = mkdtempSync(join(tmpdir(), 'routecodex-v3-anthropic-relay-hooks-red-'));
  try {
    for (const directory of ['v3', 'scripts']) {
      cpSync(resolve(repoRoot, directory), join(root, directory), {
        recursive: true,
        filter: (path) => !path.includes('/target/') && !path.includes('/build-control/'),
      });
    }
    const target = join(root, relative);
    const text = readFileSync(target, 'utf8');
    if (!text.includes(from)) throw new Error(`${name}: fixture source missing`);
    writeFileSync(target, text.split(from).join(to));
    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
    const output = `${result.stdout ?? ''}\n${result.stderr ?? ''}`;
    if (result.status === 0) failures.push(`${name}: gate unexpectedly passed`);
    else if (!diagnostic.test(output)) failures.push(`${name}: wrong diagnostic: ${output.slice(-600)}`);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

if (failures.length) {
  console.error('[test:v3-anthropic-relay-protocol-hooks-red-fixtures] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log(
  `[test:v3-anthropic-relay-protocol-hooks-red-fixtures] ok (${fixtures.length} forbidden mutations rejected)`,
);
