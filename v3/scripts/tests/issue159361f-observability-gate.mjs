#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
const cwd = fileURLToPath(new URL('../..', import.meta.url));
const tests = [
  ['routecodex-v3-provider-responses', '--test', 'general_provider', 'sse_request_accepts_json_provider_response_as_json_raw_body'],
  ['routecodex-v3-provider-responses', '--test', 'general_provider', 'json_request_accepts_sse_provider_response_as_sse_raw_body'],
  ['routecodex-v3-runtime', '--test', 'hub_relay_runtime_closeout', 'responses_relay_sse_completed_without_provider_finish_reason_keeps_absence'],
  ['routecodex-v3-server', '--lib', 'direct_sse_client_drop_without_observability_records_cancelled_terminal'],
  ['routecodex-v3-server', '--lib', 'direct_sse_stream_error_without_observability_records_failed_terminal_without_client_provider_payload'],
  ['routecodex-v3-server', '--test', 'bug0053_responses_sse_terminal_after_keepalive', 'bug0053_gateway_console_matches_failed_request'],
];
for (const [crate, ...selector] of tests) {
  const args = ['scripts/run-v3-cargo-test.mjs', '-p', crate, ...selector, '--', '--nocapture'];
  console.log(JSON.stringify({ command: process.execPath, args }));
  const result = spawnSync(process.execPath, args, { cwd, env: { ...process.env, CARGO_NET_OFFLINE: 'true' }, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 });
  process.stdout.write(result.stdout ?? '');
  process.stderr.write(result.stderr ?? '');
  if (result.error || result.status !== 0 || !/test result: ok\. [1-9]\d* passed/.test(result.stdout ?? '')) process.exit(result.status || 1);
}
