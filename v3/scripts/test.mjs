#!/usr/bin/env node
import { run } from './_common.mjs';

// The Cargo test runner owns the timeout and waits for its process group to exit.
const cargoOwnsTimeout = { timeoutMs: false };

await run(
  'node',
  [
    'scripts/run-v3-cargo-test.mjs',
    '--locked',
    '--workspace',
    '--exclude',
    'routecodex-v3-cli',
    '--exclude',
    'routecodex-v3-lifecycle',
    '--',
    '--test-threads=1',
    '--nocapture',
  ],
  cargoOwnsTimeout,
);
await run(
  'npm',
  ['run', '--silent', 'test:v3-managed-server-lifecycle'],
  { ...cargoOwnsTimeout, tempDir: false },
);
await run(
  'node',
  [
    'scripts/run-v3-cargo-test.mjs',
    '--locked',
    '-p',
    'routecodex-v3-cli',
    '--test',
    'foundation_cli',
    '--test',
    'h2_p6_controlled_replay',
    '--test',
    'shared_sample_retention_blackbox',
    '--test',
    'h2_chat_direct_isolation',
    '--test',
    'goaichat_hosted_tool_history_blackbox',
    '--test',
    'provider_account_pool_blackbox',
    '--test',
    'opencode_zen_tcm_bridge_blackbox',
    '--test',
    'managed_restart_control_budget_blackbox',
    '--test',
    'user_config_cli',
    '--test',
    'user_config_provider_request_dry_run',
    '--test',
    'provider_reasoning_effort_policy_blackbox',
    '--test',
    'responses_custom_tool_function_compat_blackbox',
    '--test',
    'vr_full_function_controlled_replay',
    '--',
    '--nocapture',
  ],
  cargoOwnsTimeout,
);
process.stdout.write('[v3 test] PASS\n');
