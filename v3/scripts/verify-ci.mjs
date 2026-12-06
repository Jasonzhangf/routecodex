#!/usr/bin/env node
import { run } from './_common.mjs';

await run('node', ['scripts/verify.mjs'], { timeoutMs: 25 * 60_000 });
await run('npm', ['run', '--silent', 'test:v3-gate-severity-regression']);
await run('npm', ['run', '--silent', 'test:v3-verify-red-failure-aggregation-regression']);
await run('npm', ['run', '--silent', 'test:v3-cargo-test-stack-env-regression']);
await run('npm', ['run', '--silent', 'test:v3-cargo-test-timeout-regression']);
await run('node', ['scripts/verify-red.mjs'], { timeoutMs: 30 * 60_000 });
// Each test phase owns its timeout. Let the phases complete within their own budgets.
await import('./test.mjs');
if (!process.argv.includes('--skip-release-build')) {
  await run('node', ['scripts/build.mjs'], { timeoutMs: 25 * 60_000 });
}
process.stdout.write('[v3 verify:ci] PASS\n');
