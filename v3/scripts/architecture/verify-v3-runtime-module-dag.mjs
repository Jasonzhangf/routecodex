#!/usr/bin/env node
// V3 runtime intra-crate module dependency ratchet.
//
// verify-v3-module-boundaries validates declared module ownership and crate
// dependency contracts. It deliberately does not scan crate-internal
// `crate::` references, so runtime top-level modules can acquire reverse or
// cyclic edges while every declared gate stays green.
//
// This gate freezes the current runtime top-level dependency graph in
// docs/architecture/v3-runtime-module-dependency-baseline.json. A new edge or
// growth of an existing edge fails. Removing references is always allowed and
// is reported as reduced debt. Updating the baseline is an explicit review
// change, not an incidental side effect of a normal code edit.

import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const defaultRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const root = process.env.ROUTECODEX_V3_SOURCE_ROOT
  ? resolve(process.env.ROUTECODEX_V3_SOURCE_ROOT)
  : defaultRoot;
const runtimeSrc = resolve(root, 'v3/crates/routecodex-v3-runtime/src');
const baselinePath = resolve(root, 'docs/architecture/v3-runtime-module-dependency-baseline.json');

function fail(message) {
  failures.push(message);
}

const failures = [];

function moduleNameFromFile(name) {
  return name.endsWith('.rs') ? name.slice(0, -3) : name;
}

function listRuntimeModules() {
  const modules = new Set();
  for (const entry of readdirSync(runtimeSrc, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (entry.name !== 'tests' && entry.name !== 'target') modules.add(entry.name);
    } else if (entry.isFile() && entry.name.endsWith('.rs') && entry.name !== 'lib.rs') {
      modules.add(moduleNameFromFile(entry.name));
    }
  }
  return modules;
}

function listProductionRustFiles(directory, out = []) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== 'tests' && entry.name !== 'target') listProductionRustFiles(path, out);
    } else if (
      entry.isFile()
      && entry.name.endsWith('.rs')
      && entry.name !== 'tests.rs'
      && !entry.name.endsWith('_tests.rs')
      && !entry.name.endsWith('_test.rs')
    ) {
      out.push(path);
    }
  }
  return out;
}

// Replace comments and string/char literals with whitespace while preserving
// newlines. A `crate::` token inside a comment or diagnostic string must not
// create a module dependency edge.
function codeOnlyRustSource(source) {
  let out = '';
  let index = 0;
  const length = source.length;
  while (index < length) {
    const char = source[index];
    const next = source[index + 1];
    if (char === '/' && next === '/') {
      while (index < length && source[index] !== '\n') index += 1;
      continue;
    }
    if (char === '/' && next === '*') {
      let depth = 1;
      index += 2;
      while (index < length && depth > 0) {
        if (source[index] === '/' && source[index + 1] === '*') {
          depth += 1;
          index += 2;
        } else if (source[index] === '*' && source[index + 1] === '/') {
          depth -= 1;
          index += 2;
        } else {
          if (source[index] === '\n') out += '\n';
          index += 1;
        }
      }
      continue;
    }
    if ((char === 'b' || char === 'c') && next === '"') {
      index += 1;
      continue;
    }
    if (char === 'r') {
      let cursor = index + 1;
      let hashes = 0;
      while (source[cursor] === '#') {
        hashes += 1;
        cursor += 1;
      }
      if (source[cursor] === '"') {
        cursor += 1;
        const close = `"${'#'.repeat(hashes)}`;
        const end = source.indexOf(close, cursor);
        if (end !== -1) {
          const stop = end + close.length;
          for (let i = index; i < stop; i += 1) {
            if (source[i] === '\n') out += '\n';
          }
          index = stop;
          continue;
        }
      }
    }
    if (char === '"') {
      index += 1;
      while (index < length) {
        if (source[index] === '\\') {
          index += 2;
          continue;
        }
        if (source[index] === '"') {
          index += 1;
          break;
        }
        if (source[index] === '\n') out += '\n';
        index += 1;
      }
      continue;
    }
    if (char === "'") {
      const charLiteral = /^'(?:\\(?:u\{[0-9A-Fa-f_]{1,6}\}|x[0-9A-Fa-f]{2}|.)|[^'\\])'/.exec(
        source.slice(index, index + 18),
      );
      if (charLiteral) {
        index += charLiteral[0].length;
        continue;
      }
    }
    out += char;
    index += 1;
  }
  return out;
}

function ownerModule(relativePath) {
  const parts = relativePath.split(sep);
  return parts.length === 1 ? moduleNameFromFile(parts[0]) : parts[0];
}

if (!existsSync(runtimeSrc)) {
  console.error(`[verify:v3-runtime-module-dag] missing runtime source: ${runtimeSrc}`);
  process.exit(1);
}
if (!existsSync(baselinePath)) {
  console.error(`[verify:v3-runtime-module-dag] missing dependency baseline: ${baselinePath}`);
  process.exit(1);
}

let baseline;
try {
  baseline = JSON.parse(readFileSync(baselinePath, 'utf8'));
} catch (error) {
  console.error(`[verify:v3-runtime-module-dag] invalid baseline JSON: ${error.message}`);
  process.exit(1);
}
if (baseline.version !== 1 || !baseline.edges || typeof baseline.edges !== 'object') {
  console.error('[verify:v3-runtime-module-dag] baseline must declare version=1 and an edges object');
  process.exit(1);
}
if (baseline.source_root && baseline.source_root !== 'v3/crates/routecodex-v3-runtime/src') {
  console.error(`[verify:v3-runtime-module-dag] unexpected baseline source_root: ${baseline.source_root}`);
  process.exit(1);
}

const modules = listRuntimeModules();
const files = listProductionRustFiles(runtimeSrc);
const edgeFiles = new Map();
// A crate-root import can hide a dependency on a definition module even when
// lib.rs or another module re-exports it via a grouped or wildcard use.
const scannedSources = [];
const rootReferences = new Map();
const referencePattern = /\bcrate::([A-Za-z_][A-Za-z0-9_]*)/gu;

for (const file of files) {
  const relativePath = relative(runtimeSrc, file);
  const from = ownerModule(relativePath);
  if (!modules.has(from)) continue;
  const source = codeOnlyRustSource(readFileSync(file, 'utf8'));
  scannedSources.push({ relativePath, from, source });
  for (const match of source.matchAll(referencePattern)) {
    const to = match[1];
    if (modules.has(to)) {
      if (to === from) continue;
      const edge = `${from}->${to}`;
      if (!edgeFiles.has(edge)) edgeFiles.set(edge, new Set());
      edgeFiles.get(edge).add(relativePath);
      continue;
    }
    if (!rootReferences.has(to)) rootReferences.set(to, []);
    rootReferences.get(to).push({ from, path: relativePath });
  }
}

// Resolve crate-root symbols to the module that defines them, not the module
// that merely re-exports them. Unresolved symbols can be external-crate
// re-exports and are outside the intra-crate module graph.
for (const [name, occurrences] of rootReferences) {
  const definitionPattern = new RegExp(
    `\\bpub(?:\\([^)]*\\))?\\s+(?:async\\s+)?(?:unsafe\\s+)?(?:struct|enum|type|trait|fn|const|static)\\s+${name}\\b`,
    'gu',
  );
  const ownerModules = new Set();
  for (const { from, source } of scannedSources) {
    if (definitionPattern.test(source)) ownerModules.add(from);
    definitionPattern.lastIndex = 0;
  }
  if (ownerModules.size === 0) continue;
  const hubPaths = [];
  for (const { from, path } of occurrences) {
    if (from === 'hub_v1') hubPaths.push(path);
    for (const owner of ownerModules) {
      if (owner === from) continue;
      const edge = `${from}->${owner}`;
      if (!edgeFiles.has(edge)) edgeFiles.set(edge, new Set());
      edgeFiles.get(edge).add(path);
    }
  }
  if (ownerModules.has('kernel') && hubPaths.length > 0) {
    fail(`hub_v1->kernel via crate::${name} (${hubPaths.length} references): ${[...new Set(hubPaths)].join(', ')}`);
  }
}

const allowed = baseline.edges;
const added = [];
const grown = [];
const reduced = [];

for (const [edge, paths] of [...edgeFiles.entries()].sort(([left], [right]) => left.localeCompare(right))) {
  const limit = allowed[edge];
  if (typeof limit !== 'number') {
    added.push(`${edge} (${paths.size} file${paths.size === 1 ? '' : 's'}): ${[...paths].sort().join(', ')}`);
    continue;
  }
  if (paths.size > limit) {
    grown.push(`${edge}: ${paths.size} files > baseline ${limit}: ${[...paths].sort().join(', ')}`);
  } else if (paths.size < limit) {
    reduced.push(`${edge}: ${paths.size} files < baseline ${limit}`);
  }
}

for (const [edge, limit] of Object.entries(allowed)) {
  const current = edgeFiles.get(edge)?.size ?? 0;
  if (current === 0) reduced.push(`${edge}: 0 files < baseline ${limit}`);
}

for (const entry of added) fail(`new runtime top-level module edge ${entry}`);
for (const entry of grown) fail(`runtime top-level module edge grew ${entry}`);

const cyclicPairs = [];
const nodeSet = new Set();
for (const edge of edgeFiles.keys()) {
  const [from, to] = edge.split('->');
  nodeSet.add(from);
  nodeSet.add(to);
}
for (const edge of edgeFiles.keys()) {
  const [from, to] = edge.split('->');
  if (from < to && edgeFiles.has(`${to}->${from}`)) cyclicPairs.push(`${from}<->${to}`);
}

if (failures.length > 0) {
  console.error(`[verify:v3-runtime-module-dag] failed (${failures.length})`);
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

const summary = [
  `files=${files.length}`,
  `modules=${modules.size}`,
  `edges=${edgeFiles.size}`,
  `cyclic_pairs=${cyclicPairs.length}`,
  `reduced_edges=${reduced.length}`,
];
console.log(`[verify:v3-runtime-module-dag] ok (${summary.join('; ')})`);
if (cyclicPairs.length > 0) {
  console.log(`[verify:v3-runtime-module-dag] known debt: ${cyclicPairs.join(', ')}`);
}
for (const entry of reduced.slice(0, 20)) {
  console.log(`[verify:v3-runtime-module-dag] reduced ${entry}`);
}