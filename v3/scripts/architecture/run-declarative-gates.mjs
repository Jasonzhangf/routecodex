#!/usr/bin/env node
/**
 * Unified declarative static gate runner for V3 architecture & repo invariants.
 * Supports path existence, substring/regex assertions, forbidden imports,
 * file size budgets (maxLines / maxBytes), and built-in red-fixture self-test.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '../../..');
const DEFAULT_MANIFEST = path.join(__dirname, 'declarative-gates.json');

function parseArgs(argv) {
  let manifestPath = DEFAULT_MANIFEST;
  let gateFilter = null;
  let scanRoot = process.env.ROUTECODEX_PROVIDER_RESPONSE_ERRORERR_SCAN_ROOT
    ? path.resolve(REPO_ROOT, process.env.ROUTECODEX_PROVIDER_RESPONSE_ERRORERR_SCAN_ROOT)
    : REPO_ROOT;
  let selfTest = false;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--manifest' && argv[i + 1]) {
      manifestPath = path.resolve(argv[i + 1]);
      i += 1;
    } else if (argv[i] === '--gate' && argv[i + 1]) {
      gateFilter = argv[i + 1];
      i += 1;
    } else if (argv[i] === '--root' && argv[i + 1]) {
      scanRoot = path.resolve(argv[i + 1]);
      i += 1;
    } else if (argv[i] === '--self-test') {
      selfTest = true;
    }
  }
  return { manifestPath, gateFilter, scanRoot, selfTest };
}

function compileRegex(spec) {
  if (typeof spec === 'string') return new RegExp(spec, 'm');
  return new RegExp(spec.pattern, spec.flags ?? 'm');
}

export function runGate(gate, scanRoot = REPO_ROOT) {
  const errors = [];

  for (const relPath of gate.mustExist ?? []) {
    const absPath = path.resolve(scanRoot, relPath);
    if (!fs.existsSync(absPath)) {
      errors.push(`missing required path: ${relPath}`);
    }
  }

  for (const relPath of gate.mustNotExist ?? []) {
    const absPath = path.resolve(scanRoot, relPath);
    if (fs.existsSync(absPath)) {
      errors.push(`forbidden path still exists: ${relPath}`);
    }
  }

  for (const rule of gate.assertions ?? []) {
    const targets = Array.isArray(rule.files) ? rule.files : [rule.file];
    for (const relFile of targets) {
      const absPath = path.resolve(scanRoot, relFile);
      if (!fs.existsSync(absPath)) {
        errors.push(`assertion target missing: ${relFile}`);
        continue;
      }
      const stat = fs.statSync(absPath);
      const content = fs.readFileSync(absPath, 'utf8');

      for (const needle of rule.mustContain ?? []) {
        if (!content.includes(needle)) {
          errors.push(`${relFile}: missing required substring "${needle}"`);
        }
      }
      for (const needle of rule.mustNotContain ?? []) {
        if (content.includes(needle)) {
          errors.push(`${relFile}: contains forbidden substring "${needle}"`);
        }
      }
      for (const rxSpec of rule.mustMatch ?? []) {
        const rx = compileRegex(rxSpec);
        if (!rx.test(content)) {
          errors.push(`${relFile}: failed mustMatch ${rx}`);
        }
      }
      for (const rxSpec of rule.mustNotMatch ?? []) {
        const rx = compileRegex(rxSpec);
        if (rx.test(content)) {
          errors.push(`${relFile}: matched forbidden pattern ${rx}`);
        }
      }
      for (const forbidden of rule.forbiddenImports ?? []) {
        const lines = content.split('\n');
        for (let idx = 0; idx < lines.length; idx += 1) {
          const line = lines[idx];
          const rustImport = new RegExp(`^\\s*use\\s+(?:[a-zA-Z0-9_]+::)*${forbidden}\\b`);
          const jsImport = new RegExp(`(?:from|import)\\s+["'][^"']*${forbidden}[^"']*["']`);
          if (rustImport.test(line) || jsImport.test(line)) {
            errors.push(`${relFile}:${idx + 1}: forbidden import "${forbidden}" -> ${line.trim()}`);
          }
        }
      }
      if (typeof rule.maxLines === 'number') {
        const lines = content.split('\n').length;
        if (lines > rule.maxLines) {
          errors.push(`${relFile}: line count ${lines} exceeds maxLines=${rule.maxLines}`);
        }
      }
      if (typeof rule.maxBytes === 'number' && stat.size > rule.maxBytes) {
        errors.push(`${relFile}: byte size ${stat.size} exceeds maxBytes=${rule.maxBytes}`);
      }
    }
  }

  if (gate.script) {
    const res = spawnSync('node', [path.resolve(scanRoot, gate.script)], {
      cwd: scanRoot,
      stdio: 'pipe',
      encoding: 'utf8',
    });
    if (res.status !== 0) {
      errors.push(`script ${gate.script} failed (exit=${res.status ?? 'null'})`);
    }
  }

  return errors;
}

function runSelfTest() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'rcc-declarative-gates-selftest-'));
  try {
    fs.writeFileSync(path.join(tmp, 'clean.rs'), 'use std::fmt;\nfn ok() {}\n');
    fs.writeFileSync(path.join(tmp, 'dirty.rs'), 'use routecodex_v3_runtime::foo;\n// forbidden\nline3\nline4\n');
    fs.writeFileSync(path.join(tmp, 'forbidden.txt'), 'x');

    const cleanErrors = runGate({
      id: 'clean',
      mustExist: ['clean.rs'],
      mustNotExist: ['absent.txt'],
      assertions: [{
        file: 'clean.rs',
        mustMatch: ['fn ok\\(\\)'],
        mustNotMatch: ['panic!'],
        forbiddenImports: ['routecodex_v3_runtime'],
        maxLines: 10,
        maxBytes: 200,
      }],
    }, tmp);
    if (cleanErrors.length !== 0) {
      throw new Error(`self-test clean gate failed: ${cleanErrors.join('; ')}`);
    }

    const redChecks = [
      ['mustExist', { id: 'r1', mustExist: ['missing.rs'] }, 'missing required path'],
      ['mustNotExist', { id: 'r2', mustNotExist: ['forbidden.txt'] }, 'forbidden path still exists'],
      ['mustMatch', { id: 'r3', assertions: [{ file: 'clean.rs', mustMatch: ['fn nope'] }] }, 'failed mustMatch'],
      ['mustNotMatch', { id: 'r4', assertions: [{ file: 'dirty.rs', mustNotMatch: ['forbidden'] }] }, 'matched forbidden pattern'],
      ['forbiddenImports', { id: 'r5', assertions: [{ file: 'dirty.rs', forbiddenImports: ['routecodex_v3_runtime'] }] }, 'forbidden import'],
      ['maxLines', { id: 'r6', assertions: [{ file: 'dirty.rs', maxLines: 2 }] }, 'exceeds maxLines'],
      ['maxBytes', { id: 'r7', assertions: [{ file: 'dirty.rs', maxBytes: 5 }] }, 'exceeds maxBytes'],
    ];
    for (const [label, gate, expected] of redChecks) {
      const errs = runGate(gate, tmp);
      if (!errs.some((e) => e.includes(expected))) {
        throw new Error(`self-test ${label} failed to catch "${expected}": ${errs.join('; ')}`);
      }
    }
    console.log(`[verify:v3-declarative-gates] self-test ok (${redChecks.length} red fixtures + 1 clean)`);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

function main() {
  const { manifestPath, gateFilter, scanRoot, selfTest } = parseArgs(process.argv.slice(2));
  if (selfTest) {
    runSelfTest();
    return;
  }
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const gates = (manifest.gates ?? []).filter((g) => !gateFilter || g.id === gateFilter);
  if (gates.length === 0) {
    console.error(`[verify:v3-declarative-gates] no matching gates found (filter=${gateFilter ?? 'none'})`);
    process.exit(1);
  }

  const failures = [];
  for (const gate of gates) {
    const errors = runGate(gate, scanRoot);
    if (errors.length > 0) {
      failures.push({ id: gate.id, errors });
      console.error(`[verify:v3-declarative-gates] FAIL ${gate.id}:`);
      if (gate.description) console.error(`  (${gate.description})`);
      for (const err of errors) {
        console.error(`  - ${err}`);
      }
    } else {
      console.log(`[verify:v3-declarative-gates] PASS ${gate.id}`);
    }
  }

  if (failures.length > 0) {
    console.error(`[verify:v3-declarative-gates] ${failures.length}/${gates.length} gate(s) failed`);
    process.exit(1);
  }

  console.log(`[verify:v3-declarative-gates] ok (${gates.length}/${gates.length} gates passed)`);
}

main();
