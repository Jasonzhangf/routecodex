import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

// Policy gate for the single macOS code-signing owner. Every entrypoint that
// publishes a CLI binary must delegate signing to scripts/lib/codesign-identity.mjs;
// an ad-hoc signature (`codesign -s -`) is never an acceptable fallback.
const v3Root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const read = (relativePath) => fs.readFileSync(path.join(v3Root, relativePath), 'utf8');

const SIGNING_ENTRYPOINTS = ['scripts/pack-release.mjs', 'scripts/copy-cli-bin.mjs'];
const OWNER_MODULE = 'scripts/lib/codesign-identity.mjs';

test('signing entrypoints delegate to the single codesign owner', () => {
  for (const entrypoint of SIGNING_ENTRYPOINTS) {
    const source = read(entrypoint);
    assert.match(
      source,
      /from '\.\/lib\/codesign-identity\.mjs'/u,
      `${entrypoint} must import the codesign owner`,
    );
    assert.doesNotMatch(
      source,
      /spawnSync\(\s*'codesign'/u,
      `${entrypoint} must not spawn codesign directly`,
    );
    assert.doesNotMatch(
      source,
      /'codesign',\s*\[\s*'-s',\s*'-'/u,
      `${entrypoint} must not pass the ad-hoc identity`,
    );
  }
});

test('generated installer verifies the published signature instead of ad-hoc signing', () => {
  const source = read('scripts/pack-release.mjs');
  assert.doesNotMatch(
    source,
    /codesign -s -/u,
    'generated install.sh must not ad-hoc sign published binaries',
  );
  assert.match(
    source,
    /codesign --verify --strict/u,
    'generated install.sh must fail closed on an unverifiable signature',
  );
});

function runOwner(args, env) {
  return spawnSync(process.execPath, [OWNER_MODULE, ...args], {
    cwd: v3Root,
    encoding: 'utf8',
    env: { ...process.env, ...env },
  });
}

function displaySignature(targetPath) {
  return spawnSync('codesign', ['-dvvv', targetPath], { encoding: 'utf8' });
}

function stageUnsignedBinary(directory) {
  const target = path.join(directory, 'staged-binary');
  fs.copyFileSync('/bin/echo', target);
  fs.chmodSync(target, 0o755);
  spawnSync('codesign', ['--remove-signature', target], { encoding: 'utf8' });
  const display = displaySignature(target);
  assert.notEqual(display.status, 0, 'staged fixture must start unsigned');
  return target;
}

test('owner CLI fails closed on an unusable identity instead of signing ad-hoc', { skip: process.platform !== 'darwin' }, () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'rcc-codesign-fail-closed-'));
  try {
    const target = stageUnsignedBinary(directory);
    const result = runOwner(['--sign', target], { RCC_CODESIGN_IDENTITY: 'no-such-identity-rcc' });
    assert.equal(result.status, 2, `owner CLI must exit 2: ${result.stderr}`);
    assert.match(result.stderr, /no valid macOS codesigning identity/u);
    const display = displaySignature(target);
    assert.notEqual(
      display.status,
      0,
      'a rejected identity must leave the binary unsigned (no ad-hoc downgrade)',
    );
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test('owner CLI signs and verifies an effective Apple certificate', { skip: process.platform !== 'darwin' }, (t) => {
  const probe = runOwner([], {});
  if (probe.status !== 0) {
    t.skip(`no usable keychain identity on this host: ${probe.stderr.trim()}`);
    return;
  }
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'rcc-codesign-effective-'));
  try {
    const target = stageUnsignedBinary(directory);
    const sign = runOwner(['--sign', target], {});
    assert.equal(sign.status, 0, `owner CLI sign failed: ${sign.stderr}`);
    const verify = runOwner(['--verify', target], {});
    assert.equal(verify.status, 0, `owner CLI verify failed: ${verify.stderr}`);
    assert.match(verify.stdout, /\[codesign-identity\] verified .* with Team [A-Z0-9]{10}/u);
    const display = displaySignature(target);
    assert.match(
      `${display.stdout}\n${display.stderr}`,
      /Authority=Apple Development: /u,
      'signed binary must carry the Apple Development chain',
    );
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});
