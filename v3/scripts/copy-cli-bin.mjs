#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { resolveCodesignIdentity, signExecutableWithIdentity } from './lib/codesign-identity.mjs';

const v3Root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const manifestPath = path.join(v3Root, 'Cargo.toml');
const sourceBin = path.join(v3Root, 'target', 'release', process.platform === 'win32' ? 'rccv3.exe' : 'rccv3');
const targetBin = path.join(v3Root, 'dist', 'bin', process.platform === 'win32' ? 'rccv3.exe' : 'rccv3');
const hooksBinaryName =
  process.platform === 'win32' ? 'rccv3-hooksd.exe' : 'rccv3-hooksd';
const sourceHooksBin = path.join(v3Root, 'target', 'release', hooksBinaryName);
const targetHooksBin = path.join(v3Root, 'dist', 'bin', hooksBinaryName);

function fail(message) {
  console.error(`[copy-v3-cli-bin] ${message}`);
  process.exit(2);
}

if (!fs.existsSync(manifestPath)) {
  fail(`missing V3 manifest: ${manifestPath}`);
}

const env = { ...process.env };
if (!Object.prototype.hasOwnProperty.call(env, 'CARGO_NET_OFFLINE')) {
  env.CARGO_NET_OFFLINE = 'true';
}

const result = spawnSync('cargo', [
  'build',
  '--locked',
  '--release',
  '--manifest-path',
  manifestPath,
  '-p',
  'routecodex-v3-cli',
  '-p',
  'routecodex-v3-hooks',
], { cwd: v3Root, env, stdio: 'inherit' });

if ((result.status ?? 0) !== 0) {
  fail('cargo build failed for routecodex-v3-cli');
}
if (!fs.existsSync(sourceBin)) {
  fail(`built V3 CLI binary not found: ${sourceBin}`);
}
if (!fs.existsSync(sourceHooksBin)) {
  fail(`built V3 hooks sidecar binary not found: ${sourceHooksBin}`);
}

fs.mkdirSync(path.dirname(targetBin), { recursive: true });
// macOS signing goes through the single codesign owner. An unusable keychain
// identity fails closed here; an ad-hoc signature (`codesign -s -`) is never a
// fallback, and non-darwin platforms keep their unsigned behavior.
const signingIdentity = resolveCodesignIdentity();
for (const [source, target] of [
  [sourceBin, targetBin],
  [sourceHooksBin, targetHooksBin],
]) {
  const temporaryBin = path.join(
    path.dirname(target),
    `.${path.basename(target)}.${process.pid}.${Date.now()}.tmp`,
  );
  fs.copyFileSync(source, temporaryBin);
  if (process.platform !== 'win32') {
    fs.chmodSync(temporaryBin, 0o755);
  }
  if (signingIdentity) {
    try {
      signExecutableWithIdentity(signingIdentity, temporaryBin);
    } catch (error) {
      fs.rmSync(temporaryBin, { force: true });
      fail(error instanceof Error ? error.message : String(error));
    }
  }
  fs.renameSync(temporaryBin, target);
  console.log(
    `[copy-v3-cli-bin] copied ${path.relative(v3Root, source)} -> ${path.relative(v3Root, target)}`,
  );
}
