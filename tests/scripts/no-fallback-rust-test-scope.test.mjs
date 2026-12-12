import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';

const script = path.resolve('scripts/architecture/verify-no-fallback-diff.mjs');
const sourceConfig = readFileSync('docs/architecture/no-fallback-diff-rules.json', 'utf8');
const modulePath = 'v3/crates/routecodex-v3-lifecycle/src/hooks_sidecar/tests.rs';
const ownerPath = 'v3/crates/routecodex-v3-lifecycle/src/hooks_sidecar.rs';

test('all-files no-fallback gate excludes the cfg(test) hooks module and still rejects product code', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'rcc-no-fallback-source-'));
  const write = (file, text) => {
    const absolute = path.join(root, file);
    mkdirSync(path.dirname(absolute), { recursive: true });
    writeFileSync(absolute, text);
  };
  const run = () => spawnSync(process.execPath, [script, '--all'], { cwd: root, encoding: 'utf8' });
  try {
    write('docs/architecture/no-fallback-diff-rules.json', sourceConfig);
    write(modulePath, 'assert!(detail.is_some(), "degraded detail must name the unavailable capability");\n');
    write(ownerPath, '#[cfg(test)]\nmod tests;\nfn production() {}\n');
    const testOnly = run();
    assert.equal(testOnly.status, 0, testOnly.stderr);

    write(ownerPath, 'fn production() {\n    fallback();\n}\n');
    const productFallback = run();
    assert.equal(productFallback.status, 1, productFallback.stdout);
    assert.match(productFallback.stderr, /hooks_sidecar\.rs:2 \[fallback-keyword\]/);

    write(ownerPath, 'fn production() {\n    record("degraded output");\n}\n');
    const productDegraded = run();
    assert.equal(productDegraded.status, 1, productDegraded.stdout);
    assert.match(productDegraded.stderr, /hooks_sidecar\.rs:2 \[degrade-keyword\]/);

    write(ownerPath, 'fn production() {}\n');
    write('v3/crates/routecodex-v3-lifecycle/src/hooks_sidecar/real_transport.rs', 'fn production() {\n    fallback();\n}\n');
    const neighboringProduct = run();
    assert.equal(neighboringProduct.status, 1, neighboringProduct.stdout);
    assert.match(neighboringProduct.stderr, /real_transport\.rs:2 \[fallback-keyword\]/);

    write('v3/crates/routecodex-v3-lifecycle/src/hooks_sidecar/real_transport.rs', 'fn production() {}\n');
    write('v3/crates/routecodex-v3-runtime/src/provider_probe_fairness_tests.rs', 'assert!(available, "eligible fallback must deliver");\n');
    write('v3/crates/routecodex-v3-runtime/src/provider_probe_lifecycle.rs', '#[cfg(test)]\n#[path = "provider_probe_fairness_tests.rs"]\nmod provider_probe_fairness_tests;\n');
    const fairnessTestOnly = run();
    assert.equal(fairnessTestOnly.status, 0, fairnessTestOnly.stderr);

    write('v3/crates/routecodex-v3-runtime/src/provider_probe_lifecycle.rs', 'fn production() {\n    fallback();\n}\n');
    const fairnessProduct = run();
    assert.equal(fairnessProduct.status, 1, fairnessProduct.stdout);
    assert.match(fairnessProduct.stderr, /provider_probe_lifecycle\.rs:2 \[fallback-keyword\]/);
  } finally {
    rmSync(root, { recursive: true, force: true });
    assert.equal(existsSync(root), false);
  }
});

test('active_keys_fsm allows only V3ActiveKeyMemberState::Degraded variant syntax and rejects real fallback/degradation', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'rcc-no-fallback-fsm-'));
  const write = (file, text) => {
    const absolute = path.join(root, file);
    mkdirSync(path.dirname(absolute), { recursive: true });
    writeFileSync(absolute, text);
  };
  const run = () => spawnSync(process.execPath, [script, '--all'], { cwd: root, encoding: 'utf8' });
  const fsmFile = 'v3/crates/routecodex-v3-target/src/active_keys_fsm.rs';
  try {
    write('docs/architecture/no-fallback-diff-rules.json', sourceConfig);
    write(
      fsmFile,
      'pub enum V3ActiveKeyMemberState {\n    Active,\n    Degraded { consecutive_failures: u32 },\n    Held,\n}\nfn label(s: V3ActiveKeyMemberState) -> &\'static str {\n    match s { V3ActiveKeyMemberState::Degraded { .. } => "active_streak", _ => "ok" }\n}\n',
    );
    const okRes = run();
    assert.equal(okRes.status, 0, okRes.stderr);

    write(
      fsmFile,
      'pub enum V3ActiveKeyMemberState {\n    Degraded { consecutive_failures: u32 },\n}\nfn illegal_branch() {\n    record("degraded output");\n}\n',
    );
    const badDegrade = run();
    assert.equal(badDegrade.status, 1, badDegrade.stdout);
    assert.match(badDegrade.stderr, /active_keys_fsm\.rs:5 \[degrade-keyword\]/);

    write(fsmFile, 'fn illegal_fallback() {\n    fallback();\n}\n');
    const badFallback = run();
    assert.equal(badFallback.status, 1, badFallback.stdout);
    assert.match(badFallback.stderr, /active_keys_fsm\.rs:2 \[fallback-keyword\]/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
