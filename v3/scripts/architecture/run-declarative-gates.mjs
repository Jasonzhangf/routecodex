#!/usr/bin/env node
/**
 * Unified declarative static gate runner for V3 architecture & repo invariants.
 * Reads a JSON gate manifest and aggregates all independent failures.
 */

import fs from 'node:fs';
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
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--manifest' && argv[i + 1]) {
      manifestPath = path.resolve(argv[i + 1]);
      i += 1;
    } else if (argv[i] === '--gate' && argv[i + 1]) {
      gateFilter = argv[i + 1];
      i += 1;
    }
  }
  return { manifestPath, gateFilter };
}

function runGate(gate) {
  const errors = [];

  for (const relPath of gate.mustExist ?? []) {
    const absPath = path.resolve(REPO_ROOT, relPath);
    if (!fs.existsSync(absPath)) {
      errors.push(`missing required path: ${relPath}`);
    }
  }

  for (const relPath of gate.mustNotExist ?? []) {
    const absPath = path.resolve(REPO_ROOT, relPath);
    if (fs.existsSync(absPath)) {
      errors.push(`forbidden path still exists: ${relPath}`);
    }
  }

  for (const rule of gate.assertions ?? []) {
    const absPath = path.resolve(REPO_ROOT, rule.file);
    if (!fs.existsSync(absPath)) {
      errors.push(`assertion target missing: ${rule.file}`);
      continue;
    }
    const content = fs.readFileSync(absPath, 'utf8');
    for (const needle of rule.mustContain ?? []) {
      if (!content.includes(needle)) {
        errors.push(`${rule.file}: missing required substring "${needle}"`);
      }
    }
    for (const needle of rule.mustNotContain ?? []) {
      if (content.includes(needle)) {
        errors.push(`${rule.file}: contains forbidden substring "${needle}"`);
      }
    }
    if (typeof rule.maxLines === 'number') {
      const lines = content.split('\n').length;
      if (lines > rule.maxLines) {
        errors.push(`${rule.file}: line count ${lines} exceeds maxLines=${rule.maxLines}`);
      }
    }
  }

  if (gate.script) {
    const res = spawnSync('node', [path.resolve(REPO_ROOT, gate.script)], {
      cwd: REPO_ROOT,
      stdio: 'pipe',
      encoding: 'utf8',
    });
    if (res.status !== 0) {
      errors.push(`script ${gate.script} failed (exit=${res.status ?? 'null'})`);
    }
  }

  return errors;
}

function main() {
  const { manifestPath, gateFilter } = parseArgs(process.argv.slice(2));
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const gates = (manifest.gates ?? []).filter((g) => !gateFilter || g.id === gateFilter);
  if (gates.length === 0) {
    console.error(`[verify:v3-declarative-gates] no matching gates found (filter=${gateFilter ?? 'none'})`);
    process.exit(1);
  }

  const failures = [];
  for (const gate of gates) {
    const errors = runGate(gate);
    if (errors.length > 0) {
      failures.push({ id: gate.id, errors });
      console.error(`[verify:v3-declarative-gates] FAIL ${gate.id}:`);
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
