#!/usr/bin/env node
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const repoRoot = process.cwd();
const verifier = resolve(repoRoot, 'scripts/architecture/verify-agent-p0-payload-control-guard.mjs');
const files = [
  'AGENTS.md',
  '.agents/skills/rcc-dev-skills/SKILL.md',
  '.agents/skills/rcc-v3-architecture/SKILL.md',
  'package.json',
];
const cases = [
  ['project Agent loses batch replacement ban', 'AGENTS.md', '严禁用 Python / Node / Perl / sed / awk', '允许使用 Python / Node / Perl / sed / awk'],
  ['dev skill loses explicit apply_patch requirement', '.agents/skills/rcc-dev-skills/SKILL.md', '逐文件读取并核实上下文，用 apply_patch hunk', '逐文件读取并核实上下文，手工修改'],
  ['architecture skill permits ad hoc script replacement', '.agents/skills/rcc-v3-architecture/SKILL.md', '严禁用 Python / Node / Perl', '允许用 Python / Node / Perl'],
  [
    'project Agent loses fail-fast',
    'AGENTS.md',
    '请求侧 cleanup（request-side cleanup）必须 fail-fast，禁止 silent strip',
    '请求侧 cleanup（request-side cleanup）必须 fail closed，允许 silent strip',
  ],
  ['dev skill permits silent strip', '.agents/skills/rcc-dev-skills/SKILL.md', '禁止 silent strip', '允许 silent cleanup'],
  ['architecture skill loses reverse rebuild ban', '.agents/skills/rcc-v3-architecture/SKILL.md', 'payload 不得重建控制状态', 'payload 可以重建控制状态'],
  ['architecture skill runs code review before functional verification', '.agents/skills/rcc-v3-architecture/SKILL.md', '功能验证 -> live 闭环 -> code review（code review 最后执行）', 'code review -> verify -> live 闭环（先 review）'],
  ['dev skill loses module forbidden paths review', '.agents/skills/rcc-dev-skills/SKILL.md', 'allowed/forbidden paths', 'owned paths'],
  ['root V3 architecture dispatcher bypasses V3 ownership', 'package.json', '"verify:v3-architecture-ci": "npm --prefix v3 run verify:v3-architecture-ci"', '"verify:v3-architecture-ci": "node scripts/architecture/verify-v3-architecture-ci.mjs"'],
];

const failures = [];
for (const [name, file, from, to] of cases) {
  const root = mkdtempSync(join(tmpdir(), 'agent-p0-guard-red-'));
  try {
    for (const source of files) cpSync(resolve(repoRoot, source), resolve(root, source), { recursive: true });
    const target = resolve(root, file);
    const source = readFileSync(target, 'utf8');
    if (!source.includes(from)) throw new Error(`${name}: mutation source missing`);
    writeFileSync(target, source.replace(from, to));
    const result = spawnSync(process.execPath, [verifier], { cwd: root, encoding: 'utf8' });
    if (result.status === 0) failures.push(`${name}: verifier unexpectedly passed`);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

if (failures.length) {
  console.error('[test:agent-p0-payload-control-guard-red-fixtures] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log(`[test:agent-p0-payload-control-guard-red-fixtures] ok (${cases.length} mutations rejected)`);
