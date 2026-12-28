#!/usr/bin/env node
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { caseRows } from '../../ci/consumer.mjs';
import { cargoReportFailure } from '../architecture/verify-v3-architecture-docs.mjs';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const verifier = resolve(repoRoot, 'v3/scripts/architecture/verify-v3-architecture-docs.mjs');
const files = [
  'docs/architecture/v3-resource-operation-map.yml',
  'docs/architecture/v3-function-map.yml',
  'docs/architecture/v3-mainline-call-map.yml',
  'docs/architecture/v3-verification-map.yml',
];
const originals = new Map(files.map((file) => [file, readFileSync(join(repoRoot, file), 'utf8')]));
const functions = 'docs/architecture/v3-function-map.yml';
const verification = 'docs/architecture/v3-verification-map.yml';
const protocolGate = 'cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-protocols --lib protocol_tables';
const protocolTest = 'protocol_tables::tests::finish_reason_bidi_mapping_preserves_direction_rows';
const passed = 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out';
function targetReport(crate, target, name, suffix = '123abc') {
  const executable = `${target ?? 'routecodex_v3_' + crate}-${suffix}`;
  const source = target ? `tests/${target}.rs` : 'unittests src/lib.rs';
  const record = { manifest: `crates/routecodex-v3-${crate}/Cargo.toml`, target, executable };
  return `[cargo-test-target] ${JSON.stringify(record)}\nRunning ${source} (target/debug/deps/${executable})\ntest ${name} ... ok\n${passed}`;
}
const lib = (crate, name) => targetReport(crate, null, name);
const oneTarget = lib('protocols', protocolTest);
const targetTest = 'tests::context_admission_estimate_is_advisory_ordering';
const targetPlan = '-p routecodex-v3-target';
const integration = (target, name) => targetReport('server', target, name);
const cut = 'chat_sse_provider_stream_cut_exhaustion_public';
const otherServer = [
  integration('client_cancel_terminal_public', 'client_cancel_before_business_records_one_cancel_and_session_recovers'),
  integration('client_cancel_terminal_public', 'normal_completion_body_drop_does_not_add_cancel'),
  integration('t09_four_protocol_tool_roundtrip_public', 'four_protocol_tool_roundtrip_preserves_identity_arguments_and_paired_history'),
].join('\n');
const completeServer = otherServer + '\n' + integration('no_response_adjudication_blackbox', cut);
const foreignCut = targetReport('runtime', 'no_response_adjudication_blackbox', cut, '456def');
const missingTarget = [oneTarget, completeServer,
  lib('runtime', 'diagnostics::tests::virtual_router_dry_run_projects_selected_provider_without_network_or_metadata_leak'),
  lib('target', 'tests::another')].join('\n');
const protocols = '-p routecodex-v3-protocols';
const scopeReports = [
  ['selected-target', targetPlan, lib('target', targetTest), null],
  ['target-absent', targetPlan, lib('target', 'tests::another'), targetTest],
  ['target-ignored', targetPlan, lib('target', 'tests::another').replace('test result:', `test ${targetTest} ... ignored\ntest result:`), targetTest],
  ['target-other-package', targetPlan, lib('runtime', targetTest), targetTest],
  ['workspace-target-absent', '--workspace', missingTarget, targetTest],
  ['server-actual-target', '-p routecodex-v3-server', completeServer, null],
  ['server-also-foreign', '-p routecodex-v3-server', completeServer + '\n' + foreignCut, null],
  ['server-only-foreign', '-p routecodex-v3-server', otherServer + '\n' + foreignCut, cut],
  ['server-ignored-foreign-pass', '-p routecodex-v3-server', completeServer.replace(`${cut} ... ok`, `${cut} ... ignored`) + '\n' + foreignCut, cut],
  ['server-wrong-target', '-p routecodex-v3-server', otherServer + '\n' + integration('sibling', cut), cut],
  ['server-ignored-with-sibling', '-p routecodex-v3-server', completeServer.replace(`${cut} ... ok`, `${cut} ... ignored`) + '\n' + integration('sibling', cut), cut],
  ['selected', protocols, oneTarget, null],
  ['also-doc-tests', protocols, `${oneTarget}\ntest result: ok. 0 passed; 0 failed; 0 ignored`, null],
  ['unrelated', '-p routecodex-v3-config', `test other ... ok\n${passed}`, null],
  ['missing-in-selected', protocols, `test other ... ok\n${passed}`, 'missing pass'],
  ['missing-in-workspace', '--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle', oneTarget, 'missing pass'],
  ['ignored-in-selected', protocols, `test ${protocolTest} ... ignored\ntest other ... ok\ntest result: ok. 1 passed; 0 failed; 1 ignored`, 'missing pass'],
  ['failed-sibling', protocols, `${oneTarget}\ntest result: FAILED. 0 passed; 1 failed; 0 ignored`, 'failed'],
];
const reports = [
  ['executed', `test ${protocolTest} ... ok\n${passed}`, null],
  ['serial-nocapture', `test ${protocolTest} ... fixture output\ncleanup done\nok\n\n${passed}`, null],
  ['next-test-cannot-pass-previous', `test ${protocolTest} ... fixture output\ntest unrelated ... output\nok\n${passed}`, 'missing pass'],
  ['after-summary', `test unrelated ... ok\n${passed}\ntest ${protocolTest} ... ok`, 'missing pass'],
  ['multiple-targets', `test ${protocolTest} ... ok\n${passed}\n${passed}`, 'multiple targets'],
  ['unrelated-pass', `test ${protocolTest} ... interrupted\ntest unrelated ... ok\n${passed}`, 'missing pass'],
  ['missing-report', null, 'missing Cargo report'],
  ['list-only', `${protocolTest}: test\n1 test, 0 benchmarks`, 'missing libtest result'],
  ['zero-match', 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out', 'zero tests'],
  ['all-ignored', `test ${protocolTest} ... ignored\ntest result: ok. 0 passed; 0 failed; 1 ignored`, 'ignored'],
  ['other-test', `test other ... ok\n${passed}`, 'missing pass'],
  ['failed-run', `test ${protocolTest} ... ok\ntest result: FAILED. 1 passed; 1 failed; 0 ignored`, 'failed'],
];
const fixtures = [
  { name: 'conflicting-recovery-evidence', file: verification,
    from: '  - case: provider_stream_cut_recovery\n',
    to: '  - case: provider_stream_cut_recovery\n  - case: provider_stream_cut_recovery\n',
    diagnostic: /behavior_evidence.*TABLE_RULE_AMBIGUOUS/ },
  { name: 'conflicting-cargo-binding', file: verification,
    from: '  - node: provider_stream_cut_exhaustion\n',
    to: '  - node: provider_stream_cut_exhaustion\n  - node: provider_stream_cut_exhaustion\n',
    diagnostic: /candidate_test_bindings.*TABLE_RULE_AMBIGUOUS/ },
  { name: 'stale-compiled-package', file: verification, from: 'cargo_package: routecodex-v3-protocols',
    to: 'cargo_package: routecodex-v3-runtime', diagnostic: /missing Cargo package binding for protocol_tables/ },
  ...[functions, verification].flatMap((file) => [
    {
      name: `${file} rejects a YAML object as a gate`, file,
      from: '  - npm run test:v3-p5-router-target\n',
      to: "  - 'cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-runtime nodes::tests:': -- --nocapture\n",
      diagnostic: /required_gates\[\d+\] must be a nonempty string/,
    },
    {
      name: `${file} rejects a protocol test in the old runtime package`, file,
      from: protocolGate,
      to: 'cargo test --manifest-path v3/Cargo.toml -p routecodex-v3-runtime --lib protocol_tables',
      diagnostic: /v3\.protocol_tables.*missing.*routecodex-v3-protocols --lib protocol_tables/,
    },
  ]),
  { name: 'protocol-missing-owner', file: functions, from: 'feature_id: v3.protocol_tables',
    to: 'feature_id: v3.unowned_tables', diagnostic: /function map missing v3\.protocol_tables/ },
  { name: 'protocol-stale-path', file: verification, from: 'routecodex-v3-protocols/src/protocol_tables.rs',
    to: 'routecodex-v3-runtime/src/protocol_tables.rs', diagnostic: /v3\.protocol_tables.*owner_modules/ },
  { name: 'protocol-unknown-executor', file: verification, from: protocolGate,
    to: 'mystery test protocol_tables', diagnostic: /unsupported gate executor/ },
  { name: 'protocol-zero-filter', file: verification, from: protocolGate,
    to: protocolGate + '_absent', diagnostic: /v3\.protocol_tables.*missing.*--lib protocol_tables/ },
  { name: 'routing-binding-removed', file: verification, from: 'node: routing_facts\n',
    to: 'node: removed_routing_facts\n', diagnostic: /missing.*routing_facts/ },
  { name: 'stream-cut-missing-target', file: verification,
    from: '--test no_response_adjudication_blackbox chat_sse_provider_stream_cut_exhaustion_public',
    to: '--test nonexistent chat_sse_provider_stream_cut_exhaustion_public',
    diagnostic: /missing.*no_response_adjudication_blackbox/ },
  { name: 'stream-cut-list-only', file: verification,
    from: 'chat_sse_provider_stream_cut_exhaustion_public -- --exact --nocapture',
    to: 'chat_sse_provider_stream_cut_exhaustion_public -- --exact --list',
    diagnostic: /missing.*no_response_adjudication_blackbox/ },
  { name: 'context-old-filter', file: functions,
    from: 'routecodex-v3-target --lib tests::context_admission_estimate_is_advisory_ordering -- --exact --nocapture',
    to: 'routecodex-v3-target context_admission_filters_over_limit_candidates -- --nocapture',
    diagnostic: /missing.*context_admission_estimate_is_advisory_ordering/ },
  { name: 'stream-cut-recovery-as-exhaustion', file: verification,
    from: 'fixtures: [provider-fault-stream-cut]', to: 'fixtures: [provider-error-exhaustion]',
    diagnostic: /provider_stream_cut_recovery.*provider-fault-stream-cut/ },
  { name: 'stream-cut-wrong-level', file: verification, from: 'node: provider_stream_cut_exhaustion\n    level: public_blackbox',
    to: 'node: provider_stream_cut_exhaustion\n    level: whitebox', diagnostic: /provider_stream_cut_exhaustion.*public_blackbox/ },
  {
    name: 'bound Hub edge removed',
    file: 'docs/architecture/v3-mainline-call-map.yml',
    from: 'step_id: v3-hub-req-01\n    from_node: V3HubReqInbound01ClientRaw\n    to_node: V3HubReqInbound02Normalized',
    to: 'step_id: v3-hub-req-01\n    from_node: V3HubReqInbound01ClientRaw\n    to_node: V3HubReqInbound02Normalized_REMOVED',
    diagnostic: /v3-hub-req-01 must remain adjacent/,
  },
  {
    name: 'relay D worker function map removed',
    file: 'docs/architecture/v3-function-map.yml',
    from: 'feature_id: v3.hub_relay_gate_review_surface',
    to: 'feature_id: v3.hub_relay_gate_review_surface_REMOVED',
    diagnostic: /function map missing v3\.hub_relay_gate_review_surface/,
  },
  {
    name: 'relay request mainline reverse binding removed',
    file: 'docs/architecture/v3-function-map.yml',
    from: '  - v3-hub-relay-req-03',
    to: '  - v3-hub-relay-req-03_REMOVED',
    diagnostic: /binds missing mainline step v3-hub-relay-req-03_REMOVED/,
  },
];
const root = mkdtempSync(join(tmpdir(), 'routecodex-v3-hub-data-red-'));
const failures = [];
const run = (...args) => spawnSync(process.execPath, [verifier, ...args], {
  cwd: root, encoding: 'utf8', env: { ...process.env, ROUTECODEX_V3_SOURCE_ROOT: root },
});
try {
  for (const entry of ['v3', 'package.json']) symlinkSync(join(repoRoot, entry), join(root, entry));
  for (const [file, source] of originals) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), source);
  }
  const baseline = run();
  if (baseline.status !== 0) throw new Error(`baseline failed: ${baseline.stdout}\n${baseline.stderr}`);
  for (const fixture of caseRows(fixtures, row => row.name)) {
    const source = originals.get(fixture.file);
    if (!source.includes(fixture.from)) throw new Error(`${fixture.name}: mutation input missing`);
    writeFileSync(join(root, fixture.file), source.replace(fixture.from, fixture.to));
    const result = run();
    const output = `${result.stdout ?? ''}\n${result.stderr ?? ''}`;
    if (result.status !== 1 || !fixture.diagnostic.test(output)) {
      failures.push(`${fixture.name}: wrong exit/diagnostic (${result.status}): ${output.slice(-800)}`);
    }
    writeFileSync(join(root, fixture.file), source);
  }
  for (const [id, plan, report, expected] of caseRows(scopeReports, row => row[0])) {
    const file = join(root, 'scope-' + id + '.log');
    writeFileSync(file, report);
    const result = run('--cargo-scope', plan, file);
    if (result.status !== (expected ? 1 : 0) || !result.stderr.includes(expected ?? '')) {
      failures.push(`scope-${id}: expected ${expected ?? 'pass'}, got ${result.status} ${result.stderr}`);
    }
  }
  for (const [id, report, expected] of caseRows(reports, row => row[0])) {
    if (report !== null) {
      const actual = cargoReportFailure(report, [protocolTest]);
      if (expected === null ? actual !== null : !actual?.includes(expected)) {
        failures.push(`${id}: expected ${expected ?? 'pass'}, got ${actual ?? 'pass'}`);
      }
    }
    const file = join(root, id + '.log');
    if (report !== null) writeFileSync(file, report);
    const result = run('--cargo-report', 'protocol_tables', file);
    if (result.status !== (expected ? 1 : 0) || !result.stderr.includes(expected ?? '')) {
      failures.push(`${id}: expected ${expected ?? 'pass'}, got ${result.status} ${result.stderr}`);
    }
  }
} finally {
  rmSync(root, { recursive: true, force: true });
}
if (failures.length) {
  console.error('[test:v3-hub-skeleton-doc-red-fixtures] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}
console.log(`[test:v3-hub-skeleton-doc-red-fixtures] ok (${fixtures.length} data mutations rejected)`);
