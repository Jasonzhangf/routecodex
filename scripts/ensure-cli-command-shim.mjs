#!/usr/bin/env node
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

if (
  process.env.npm_lifecycle_event === 'postinstall'
  && (process.env.npm_command === 'install' || process.env.npm_command === 'ci')
) {
  console.log('[cli-shim] skip: dependency-install lifecycle does not create CLI shims');
  process.exit(0);
}

function resolveShimDirs() {
  if (process.env.ROUTECODEX_SHIM_DIR) {
    return [path.resolve(process.env.ROUTECODEX_SHIM_DIR)];
  }
  return [path.join(os.homedir(), '.local', 'bin')];
}

function removeExistingShimPath(shimPath) {
  try {
    const stat = fs.lstatSync(shimPath);
    if (stat.isDirectory()) {
      throw new Error(`refusing to replace directory CLI shim: ${shimPath}`);
    }
    fs.rmSync(shimPath, { force: true });
  } catch (error) {
    if (error && error.code === 'ENOENT') {
      return;
    }
    throw error;
  }
}

function removeLegacyShim(shimDir, binName) {
  if (process.platform === 'win32') {
    return;
  }
  removeExistingShimPath(path.join(shimDir, binName));
}

function installDirectNativeCommand(shimDir, binName, binaryPath) {
  if (process.platform === 'win32') {
    return null;
  }
  if (!fs.existsSync(binaryPath)) {
    throw new Error(`direct V4 binary missing: ${binaryPath}`);
  }
  if (binName === 'rccv4') {
    return binaryPath;
  }

  const shimPath = path.join(shimDir, binName);
  removeExistingShimPath(shimPath);
  fs.symlinkSync(path.basename(binaryPath), shimPath);
  return shimPath;
}

function main() {
  const installed = [];
  const shimDirs = resolveShimDirs();
  for (const shimDir of shimDirs) {
    fs.mkdirSync(shimDir, { recursive: true });
    const binaryPath = path.join(shimDir, process.platform === 'win32' ? 'rccv4.exe' : 'rccv4');
    removeLegacyShim(shimDir, 'routecodex-v3');
    removeLegacyShim(shimDir, 'rccv3');
    installed.push(installDirectNativeCommand(shimDir, 'routecodex', binaryPath));
    installed.push(installDirectNativeCommand(shimDir, 'rcc', binaryPath));
    installed.push(installDirectNativeCommand(shimDir, 'rccv4', binaryPath));
  }

  for (const file of installed.filter(Boolean)) {
    console.log(`[cli-shim] installed ${file}`);
  }

  const pathEntries = (process.env.PATH || '').split(path.delimiter).filter(Boolean);
  const missing = shimDirs.filter((dir) => !pathEntries.includes(dir));
  for (const dir of missing) {
    console.warn(`[cli-shim] warning: ${dir} is not in PATH`);
  }
}

main();
