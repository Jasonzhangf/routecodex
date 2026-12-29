#!/usr/bin/env node
import assert from 'node:assert/strict';
import {
  v3Root,
  cargoMetadataFailures,
  collectIsolationFailures,
  pinnedRustToolchain,
} from '../../scripts/verify-isolation.mjs';

const completeFiles = new Set([
  'package.json',
  'package-lock.json',
  'Cargo.toml',
  'Cargo.lock',
  'rust-toolchain.toml',
  '.cargo/config.toml',
]);
const validPackage = JSON.stringify({
  scripts: {
    build: 'node scripts/build.mjs',
    verify: 'node scripts/verify-isolation.mjs',
  },
});
const noCargoFailures = () => [];
const localYaml = () => `${v3Root}/node_modules/yaml/dist/index.js`;
const symlinkRoot = '/tmp/release-root/v3';
const symlinkedLocalYaml = () => `${symlinkRoot}/node_modules/yaml/dist/index.js`;
const symlinkRealpath = (path) =>
  path.startsWith(symlinkRoot) ? `${v3Root}${path.slice(symlinkRoot.length)}` : path;
const validRead = (path) => path === 'rust-toolchain.toml'
  ? `[toolchain]\nchannel = "${pinnedRustToolchain}"\n`
  : validPackage;

const valid = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: localYaml,
});
assert.deepEqual(valid, []);

const symlinkedValid = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: symlinkedLocalYaml,
  realpath: symlinkRealpath,
});
assert.deepEqual(symlinkedValid, []);

for (const missing of ['package.json', 'package-lock.json', 'rust-toolchain.toml', '.cargo/config.toml']) {
  const failures = collectIsolationFailures({
    env: {},
    fileExists: (path) => path !== missing && completeFiles.has(path),
    read: validRead,
    inspectCargo: noCargoFailures,
    resolveNodeDependency: localYaml,
  });
  assert(failures.some((failure) => failure.includes(missing)), `missing ${missing} must fail`);
}

const externalTarget = collectIsolationFailures({
  env: { CARGO_TARGET_DIR: '/tmp/routecodex-v3-target' },
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: localYaml,
});
assert(externalTarget.some((failure) => failure.includes('external CARGO_TARGET_DIR')));

for (const rootInput of ['../scripts/', '../package.json', '../dist', '../artifacts', '../src/build-info']) {
  const failures = collectIsolationFailures({
    env: {},
    fileExists: (path) => completeFiles.has(path),
    read: (path) => path === 'rust-toolchain.toml'
      ? `[toolchain]\nchannel = "${pinnedRustToolchain}"\n`
      : JSON.stringify({ scripts: { verify: `node ${rootInput}` } }),
    inspectCargo: noCargoFailures,
    resolveNodeDependency: localYaml,
  });
  assert(failures.some((failure) => failure.includes(rootInput)), `${rootInput} must fail`);
}

const escapingCargo = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: () => ['routecodex-v3-runtime dependency servertool-core escapes V3'],
  resolveNodeDependency: localYaml,
});
assert(escapingCargo.some((failure) => failure.includes('escapes V3')));

const rootNodeModulesFallback = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: () => '/repo/node_modules/yaml/dist/index.js',
});
assert(rootNodeModulesFallback.some((failure) => failure.includes('outside v3/node_modules')));

const externalV3Fallback = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: () => '/repo/v3/node_modules/yaml/dist/index.js',
  realpath: (path) => path,
});
assert(externalV3Fallback.some((failure) => failure.includes('outside v3/node_modules')));

const missingLocalDependencyWarnings = [];
const missingLocalDependency = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: () => {
    throw new Error('module not found');
  },
  warn: (message) => missingLocalDependencyWarnings.push(message),
});
assert.deepEqual(
  missingLocalDependency.length > 0,
  true,
  'missing local yaml must make required isolation evidence fail',
);
assert(
  missingLocalDependencyWarnings.some((warning) => warning.includes('unavailable locally')),
  'missing local yaml must warn',
);

const unavailableCargoWarnings = [];
const unavailableCargo = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: (env, warn) => cargoMetadataFailures(
    env,
    warn,
    () => ({ error: new Error('spawn cargo ENOENT') }),
  ),
  resolveNodeDependency: localYaml,
  warn: (message) => unavailableCargoWarnings.push(message),
});
assert.deepEqual(
  unavailableCargo.length > 0,
  true,
  'missing cargo must make required isolation evidence fail',
);
assert(
  unavailableCargoWarnings.some((warning) => warning.includes('cargo metadata unavailable')),
  'missing cargo must warn',
);

const invalidCargoWarnings = [];
const invalidCargo = cargoMetadataFailures(
  {},
  (message) => invalidCargoWarnings.push(message),
  () => ({ status: 0, stdout: 'not-json', stderr: '' }),
);
assert(
  invalidCargo.some((failure) => failure.includes('required V3 isolation evidence unavailable')),
  'invalid cargo metadata JSON must make required isolation evidence fail',
);
assert(
  invalidCargoWarnings.some((warning) => warning.includes('not valid JSON')),
  'invalid cargo metadata JSON must retain its diagnostic warning',
);

const cargoPackage = (id, name, target, kind, path = `crates/${name}`) => ({
  id, name, manifest_path: `${v3Root}/${path}/Cargo.toml`, dependencies: [],
  targets: [{ name: target, kind: [kind] }],
});
const cli = cargoPackage('cli', 'routecodex-v3-cli', 'rccv3', 'bin');
const engine = cargoPackage('engine', 'appsdk-table-engine', 'appsdk_table_engine', 'lib');
const compat = cargoPackage('compat', 'provider-compat-core', 'provider_compat_core', 'lib');
const members = [cli.id, engine.id, compat.id];
const forbidden = [
  cargoPackage('name', 'appsdk-swift', 'other', 'lib'),
  cargoPackage('path', 'renamed', 'other', 'lib', 'bindings/swift'),
  cargoPackage('target', 'other', 'appsdk_swift', 'staticlib'),
];
const checkMetadata = (overrides) => cargoMetadataFailures({}, assert.fail, () => ({
  status: 0,
  stdout: JSON.stringify({
    workspace_root: v3Root, target_directory: `${v3Root}/target`,
    workspace_members: members, workspace_default_members: members,
    packages: [cli, engine, compat, ...forbidden], ...overrides,
  }),
}));
assert.deepEqual(checkMetadata({}), [], 'non-members must not trigger binding checks');
for (const field of ['workspace_members', 'workspace_default_members']) {
  for (const pkg of [cli, engine]) {
    const failures = checkMetadata({ [field]: members.filter((id) => id !== pkg.id) });
    assert(failures.some((failure) => failure.includes(field) && failure.includes(pkg.name)),
      `${field} must retain ${pkg.name}`);
  }
  for (const pkg of forbidden) {
    const failures = checkMetadata({ [field]: [...members, pkg.id] });
    assert(failures.some((failure) => failure.includes(field) && failure.includes('Swift binding')),
      `${field} must reject Swift binding by ${pkg.id}`);
  }
}
for (const pkg of [cli, engine]) {
  const failures = checkMetadata({ packages: [cli, engine, compat].map((p) => p === pkg ? { ...p, targets: [] } : p) });
  assert(failures.some((failure) => failure.includes(pkg.targets[0].name)), `${pkg.name} must retain its target`);
}

const floatingToolchain = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: (path) => path === 'rust-toolchain.toml' ? '[toolchain]\nchannel = "stable"\n' : validPackage,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: localYaml,
});
assert(floatingToolchain.some((failure) => failure.includes(`pin ${pinnedRustToolchain}`)));

const externalToolchain = collectIsolationFailures({
  env: { RUSTUP_TOOLCHAIN: 'stable' },
  fileExists: (path) => completeFiles.has(path),
  read: validRead,
  inspectCargo: noCargoFailures,
  resolveNodeDependency: localYaml,
});
assert(externalToolchain.some((failure) => failure.includes('external RUSTUP_TOOLCHAIN')));

for (const tempVar of ['TMPDIR', 'TMP', 'TEMP']) {
  const externalTemp = collectIsolationFailures({
    env: { [tempVar]: '/tmp/routecodex-v3-external-temp' },
    fileExists: (path) => completeFiles.has(path),
    read: validRead,
    inspectCargo: noCargoFailures,
    resolveNodeDependency: localYaml,
  });
  assert(externalTemp.some((failure) => failure.includes(`external ${tempVar}`)), `external ${tempVar} must fail`);
}

const scriptToolchainOverride = collectIsolationFailures({
  env: {},
  fileExists: (path) => completeFiles.has(path),
  read: (path) => path === 'rust-toolchain.toml'
    ? `[toolchain]\nchannel = "${pinnedRustToolchain}"\n`
    : JSON.stringify({ scripts: { test: 'cargo +stable test' } }),
  inspectCargo: noCargoFailures,
  resolveNodeDependency: localYaml,
});
assert(scriptToolchainOverride.some((failure) => failure.includes('explicit toolchain override')));

process.stdout.write('[test:v3-independent-build-isolation-red-fixtures] PASS\n');
