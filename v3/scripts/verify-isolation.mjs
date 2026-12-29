#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

export const v3Root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const pinnedRustToolchain = '1.96.1';
const require = createRequire(import.meta.url);

const requiredLocalFiles = [
  'package.json',
  'package-lock.json',
  'Cargo.toml',
  'Cargo.lock',
  'rust-toolchain.toml',
  '.cargo/config.toml',
];

function isInside(root, candidate) {
  const path = relative(root, candidate);
  return path === '' || (!path.startsWith(`..${sep}`) && path !== '..' && !isAbsolute(path));
}

function readLocal(path) {
  return readFileSync(resolve(v3Root, path), 'utf8');
}

export function cargoMetadataFailures(env = process.env, warn = () => {}, runCargo = spawnSync) {
  const result = runCargo(
    'cargo',
    ['metadata', '--locked', '--format-version', '1', '--manifest-path', resolve(v3Root, 'Cargo.toml')],
    { cwd: v3Root, env, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 },
  );
  if (result.error || result.status !== 0) {
    const detail = result.error?.message ?? result.stderr?.trim() ?? `exit ${result.status}`;
    const message = `cargo metadata unavailable; skipping V3 isolation checks: ${detail}`;
    warn(message);
    return [`required V3 isolation evidence unavailable: ${message}`];
  }
  let metadata;
  try {
    metadata = JSON.parse(result.stdout);
  } catch (error) {
    const message = `cargo metadata output was not valid JSON; skipping V3 isolation checks: ${error.message}`;
    warn(message);
    return [`required V3 isolation evidence unavailable: ${message}`];
  }
  const failures = [];
  if (resolve(metadata.workspace_root) !== v3Root) {
    failures.push(`Cargo workspace root escapes V3: ${metadata.workspace_root}`);
  }
  const suppliedTarget = String(env.CARGO_TARGET_DIR ?? '').trim();
  const expectedTarget = suppliedTarget
    ? resolve(isAbsolute(suppliedTarget) ? suppliedTarget : resolve(v3Root, suppliedTarget))
    : resolve(v3Root, 'target');
  if (resolve(metadata.target_directory) !== expectedTarget || !isInside(v3Root, expectedTarget)) {
    failures.push(`Cargo target directory escapes V3 or differs from the active V3 target: ${metadata.target_directory}`);
  }
  for (const pkg of metadata.packages) {
    for (const dependency of pkg.dependencies) {
      if (dependency.path && !isInside(v3Root, resolve(dependency.path))) {
        failures.push(`${pkg.name} dependency ${dependency.name} escapes V3: ${dependency.path}`);
      }
    }
  }
  const packages = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
  const hasTarget = (pkg, name, kind) =>
    pkg.targets.some((target) => target.name === name && target.kind.includes(kind));
  const requiredTargets = [
    ['routecodex-v3-cli', 'rccv3', 'bin'],
    ['appsdk-table-engine', 'appsdk_table_engine', 'lib'],
  ];
  const swiftManifest = resolve(v3Root, 'bindings/swift/Cargo.toml');
  for (const field of ['workspace_members', 'workspace_default_members']) {
    const members = metadata[field].map((id) => packages.get(id));
    failures.push(...requiredTargets
      .filter(([name, target, kind]) => !members.some((pkg) => pkg.name === name && hasTarget(pkg, target, kind)))
      .map(([name, target, kind]) => `${field}: missing ${name} ${kind} ${target}`));
    failures.push(...members
      .filter((pkg) => pkg.name === 'appsdk-swift' || resolve(pkg.manifest_path) === swiftManifest ||
        hasTarget(pkg, 'appsdk_swift', 'staticlib'))
      .map((pkg) => `${field}: unexpected Swift binding ${pkg.name} (${pkg.manifest_path})`));
  }
  for (const crate of ['provider-compat-core']) {
    const owners = metadata.packages.filter((pkg) => pkg.name === crate);
    if (owners.length !== 1 || !isInside(v3Root, resolve(owners[0]?.manifest_path ?? '/'))) {
      failures.push(`${crate} must have one V3-local Cargo owner`);
    }
  }
  return failures;
}

export function collectIsolationFailures({
  env = process.env,
  fileExists = (path) => existsSync(resolve(v3Root, path)),
  read = readLocal,
  inspectCargo = cargoMetadataFailures,
  resolveNodeDependency = (name) => require.resolve(name),
  realpath = (path) => realpathSync(path),
  warn = () => {},
} = {}) {
  const failures = [];
  for (const path of requiredLocalFiles) {
    if (!fileExists(path)) failures.push(`missing V3-local contract: ${path}`);
  }

  const suppliedTarget = String(env.CARGO_TARGET_DIR ?? '').trim();
  if (suppliedTarget) {
    const resolvedTarget = isAbsolute(suppliedTarget)
      ? resolve(suppliedTarget)
      : resolve(v3Root, suppliedTarget);
    if (!isInside(v3Root, resolvedTarget)) {
      failures.push(`external CARGO_TARGET_DIR is forbidden: ${resolvedTarget}`);
    }
  }

  const suppliedToolchain = String(env.RUSTUP_TOOLCHAIN ?? '').trim();
  if (suppliedToolchain && suppliedToolchain !== pinnedRustToolchain) {
    failures.push(`external RUSTUP_TOOLCHAIN is forbidden: ${suppliedToolchain}`);
  }

  for (const tempVar of ['TMPDIR', 'TMP', 'TEMP']) {
    const suppliedTemp = String(env[tempVar] ?? '').trim();
    if (!suppliedTemp) continue;
    const resolvedTemp = isAbsolute(suppliedTemp) ? resolve(suppliedTemp) : resolve(v3Root, suppliedTemp);
    if (!isInside(v3Root, resolvedTemp)) {
      failures.push(`external ${tempVar} is forbidden: ${resolvedTemp}`);
    }
  }

  if (fileExists('rust-toolchain.toml')) {
    const toolchainContract = read('rust-toolchain.toml');
    if (!toolchainContract.includes(`channel = "${pinnedRustToolchain}"`)) {
      failures.push(`V3 Rust toolchain must pin ${pinnedRustToolchain}`);
    }
  }

  if (fileExists('package.json')) {
    const pkg = JSON.parse(read('package.json'));
    const scripts = Object.values(pkg.scripts ?? {}).join('\n');
    if (/\+(?:stable|nightly|\d+(?:\.\d+){1,2})\b/u.test(scripts)) {
      failures.push('V3 package scripts must consume rust-toolchain.toml without an explicit toolchain override');
    }
    for (const forbidden of ['../scripts/', '../package.json', '../dist', '../artifacts', '../src/build-info']) {
      if (scripts.includes(forbidden)) failures.push(`V3 package scripts reference forbidden root input: ${forbidden}`);
    }
  }

  try {
    const yamlPath = resolve(resolveNodeDependency('yaml'));
    const nodeModulesRoot = resolve(v3Root, 'node_modules');
    let local = isInside(nodeModulesRoot, yamlPath);
    if (!local) {
      try {
        local = isInside(realpath(nodeModulesRoot), realpath(yamlPath));
      } catch {
        local = false;
      }
    }
    if (!local) {
      failures.push(`V3 Node dependency yaml resolved outside v3/node_modules: ${yamlPath}`);
    }
  } catch (error) {
    const message = `V3 Node dependency yaml is unavailable locally; skipping local resolution check: ${error.message}`;
    warn(message);
    failures.push(`required V3 isolation evidence unavailable: ${message}`);
  }

  failures.push(...inspectCargo(env, warn));
  return failures;
}

function main() {
  const warnings = [];
  const failures = collectIsolationFailures({ warn: (message) => warnings.push(message) });
  if (warnings.length > 0) {
    process.stderr.write(`[verify:v3-isolation] WARN\n- ${warnings.join('\n- ')}\n`);
  }
  if (failures.length > 0) {
    process.stderr.write(`[verify:v3-isolation] FAIL\n- ${failures.join('\n- ')}\n`);
    process.exitCode = 1;
    return;
  }
  process.stdout.write('[verify:v3-isolation] PASS\n');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
