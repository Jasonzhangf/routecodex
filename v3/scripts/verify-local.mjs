#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { run, v3Root } from './_common.mjs';

const repoRoot = resolve(v3Root, '..');
const tempDir = mkdtempSync(join(tmpdir(), 'rcc-verify-local-'));
const scopeFile = join(tempDir, 'scope.out');

function parseScope(text) {
  const map = {};
  for (const line of text.split(/\r?\n/)) {
    const idx = line.indexOf('=');
    if (idx > 0) {
      map[line.slice(0, idx)] = line.slice(idx + 1);
    }
  }
  return map;
}

try {
  const baseRes = spawnSync('git', ['merge-base', 'HEAD', 'origin/main'], {
    cwd: repoRoot,
    encoding: 'utf8',
  });
  const baseSha = baseRes.status === 0 ? baseRes.stdout.trim() : '';
  if (!baseSha) {
    process.stdout.write('[verify:local] origin/main merge-base unavailable; running fast verify\n');
    await run('node', ['scripts/verify.mjs'], { timeoutMs: 25 * 60_000 });
    process.exit(0);
  }

  const headRes = spawnSync('git', ['rev-parse', 'HEAD'], { cwd: repoRoot, encoding: 'utf8' });
  const headSha = headRes.stdout.trim();

  await run('sh', ['v3/ci/cargo.sh', 'run', '--quiet', '--locked'], {
    cwd: repoRoot,
    env: {
      ...process.env,
      ROUTECODEX_GATE_DIFF_BASE: baseSha,
      ROUTECODEX_GATE_DIFF_HEAD: headSha,
      ROUTECODEX_GATE_REMOTE_NAME: 'origin',
      ROUTECODEX_GATE_SCOPE_ONLY: '1',
      ROUTECODEX_GATE_EVENT_NAME: 'pull_request',
      ROUTECODEX_GATE_SCOPE_OUTPUT: scopeFile,
    },
  });

  const scope = parseScope(readFileSync(scopeFile, 'utf8'));
  process.stdout.write(`[verify:local] scope: v3=${scope.v3} v3_rust=${scope.v3_rust} v3_build=${scope.v3_build} test_args="${scope.v3_test_args ?? ''}" host=${scope.v3_test_run_host}\n`);

  if (scope.v3 !== 'true') {
    process.stdout.write('[verify:local] PASS (no V3 changes vs origin/main)\n');
    process.exit(0);
  }

  await run('npm', ['run', '--silent', 'verify:fallback-hardcode'], { cwd: repoRoot });

  if (scope.v3_rust === 'true') {
    await run('cargo', ['fmt', '--manifest-path', 'v3/Cargo.toml', '--all', '--', '--check'], { cwd: repoRoot });
    await run('npm', ['--prefix', 'v3', 'run', '--silent', 'verify:v3-clippy'], {
      cwd: repoRoot,
      env: { ...process.env, CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE ?? 'true' },
    });
  }

  if (scope.v3_session === 'true') {
    await run('npm', ['run', '--silent', 'test:v3-responses-session-admission'], { cwd: repoRoot });
  }
  if (scope.v3_provider === 'true') {
    await run('npm', ['run', '--silent', 'test:v3-provider-action-gate'], { cwd: repoRoot });
    await run('npm', ['run', '--silent', 'verify:v3-provider-action-gate'], { cwd: repoRoot });
  }
  if (scope.v3_tool === 'true') {
    await run('npm', ['run', '--silent', 'test:v3-5520-duplicate-tool-identity'], { cwd: repoRoot });
  }
  if (scope.v3_debug === 'true') {
    await run('npm', ['run', '--silent', 'test:v3-debug-contract'], { cwd: repoRoot });
    await run('npm', ['run', '--silent', 'verify:v3-debug-payload-budget'], { cwd: repoRoot });
  }
  if (scope.v3_router === 'true') {
    await run('npm', ['run', '--silent', 'test:route-classifier-semantics'], { cwd: repoRoot });
  }
  if (scope.v3_architecture === 'true') {
    await run('npm', ['run', '--silent', 'verify:v3-architecture-docs'], { cwd: repoRoot });
    await run('npm', ['run', '--silent', 'verify:v3-module-boundaries'], { cwd: repoRoot });
    await run('npm', ['run', '--silent', 'verify:v3-runtime-module-dag'], { cwd: repoRoot });
    await run('npm', ['--prefix', 'v3', 'run', '--silent', 'verify:v3-resource-map'], { cwd: repoRoot });
  }
  if (scope.v3_build === 'true') {
    const testArgs = (scope.v3_test_args || '').trim().split(/\s+/).filter(Boolean);
    if (testArgs.length > 0) {
      await run('node', ['v3/scripts/run-v3-cargo-test.mjs', ...testArgs, '--', '--nocapture'], {
        cwd: repoRoot,
        timeoutMs: false,
      });
    }
    if (scope.v3_test_run_host === 'true') {
      await run('node', ['v3/scripts/run-v3-cargo-test.mjs', '-p', 'routecodex-v3-cli', '-p', 'routecodex-v3-lifecycle', '--', '--nocapture'], {
        cwd: repoRoot,
        timeoutMs: false,
      });
    }
  }

  process.stdout.write('[verify:local] PASS (modular scoped checks)\n');
} finally {
  rmSync(tempDir, { recursive: true, force: true });
}
