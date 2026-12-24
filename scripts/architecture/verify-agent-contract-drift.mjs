#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();
const requirementsPath = path.join(root, '.appsdk/requirements.json');

function fail(message) {
  failures.push(message);
}

function read(relPath) {
  return fs.readFileSync(path.join(root, relPath), 'utf8');
}

function listRelevantSurfaces() {
  const surfaces = ['AGENTS.md', 'docs/README.md'];
  const routingDir = path.join(root, 'docs/agent-routing');
  if (fs.existsSync(routingDir)) {
    for (const entry of fs.readdirSync(routingDir, { withFileTypes: true })) {
      if (entry.isFile() && entry.name.endsWith('.md')) {
        surfaces.push(path.join('docs/agent-routing', entry.name));
      }
    }
  }
  return surfaces;
}

function activeRequirements(ledger) {
  const byId = new Map();
  for (const change of ledger.changes ?? []) {
    const result = change.result ?? {};
    const id = result.requirement_id;
    if (!id) continue;
    const version = Number(result.version ?? 0);
    const previous = byId.get(id);
    if (!previous || version >= previous.version) {
      byId.set(id, {
        version,
        status: result.status ?? 'unknown',
        text: typeof result.text === 'string' ? result.text : '',
      });
    }
  }
  return byId;
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function parseCjkNumber(value) {
  if (/^\d+$/u.test(value)) return Number(value);
  const digits = { 一: 1, 二: 2, 三: 3, 四: 4, 五: 5, 六: 6, 七: 7, 八: 8, 九: 9, 十: 10 };
  if (value.length === 1) return digits[value] ?? NaN;
  if (value.startsWith('十')) return 10 + (digits[value.slice(1)] ?? 0);
  if (value.endsWith('十')) return (digits[value[0]] ?? 0) * 10;
  if (value.includes('十')) {
    const [left, right] = value.split('十');
    return (digits[left] ?? 0) * 10 + (digits[right] ?? 0);
  }
  return NaN;
}

const failures = [];

if (!fs.existsSync(requirementsPath)) {
  console.error('[verify-agent-contract-drift] failed');
  console.error('- .appsdk/requirements.json is missing');
  process.exit(1);
}

const ledger = JSON.parse(read('.appsdk/requirements.json'));
const requirements = activeRequirements(ledger);
const surfaces = listRelevantSurfaces();
const surfaceTexts = new Map(surfaces.map((surface) => [surface, read(surface)]));

// Every explicit requirement-version reference in current contract surfaces must match
// the latest ledger version and must not point at a revoked requirement.
const versionAnchors = [];
for (const [surface, text] of surfaceTexts) {
  for (const [id, expected] of requirements) {
    const pattern = new RegExp(`${escapeRegExp(id)}\`?\\s+v(\\d+)\\b`, 'gu');
    for (const match of text.matchAll(pattern)) {
      const actual = Number(match[1]);
      versionAnchors.push(`${surface}:${id}@v${actual}`);
      if (expected.status !== 'active') {
        fail(`${surface}: references ${id} v${actual}, but the latest ledger entry is ${expected.status} (v${expected.version})`);
      } else if (actual !== expected.version) {
        fail(`${surface}: references ${id} v${actual}, but .appsdk/requirements.json active version is v${expected.version}`);
      }
    }
  }
}

// Keep critical contract references explicit so a ledger v-bump cannot silently
// leave the only authoritative summary stale.
const requiredVersionAnchors = [
  ['docs/agent-routing/15-transparent-proxy-contract.md', 'routecodex-client-provider-error-decoupling'],
  ['docs/agent-routing/15-transparent-proxy-contract.md', 'routecodex-precool-observation-and-healthy-alternative'],
  ['docs/agent-routing/15-transparent-proxy-contract.md', 'routecodex-active-key-queue'],
];
for (const [surface, id] of requiredVersionAnchors) {
  const expected = requirements.get(id);
  if (!expected) {
    fail(`${surface}: cannot verify ${id}; requirement is missing from ledger`);
    continue;
  }
  if (expected.status !== 'active') {
    fail(`${surface}: required anchor ${id} is ${expected.status}, not active`);
    continue;
  }
  const pattern = new RegExp(`${escapeRegExp(id)}\`?\\s+v${expected.version}\\b`, 'u');
  if (!pattern.test(surfaceTexts.get(surface) ?? read(surface))) {
    fail(`${surface}: missing explicit active reference ${id} v${expected.version}`);
  }
}

// Critical numeric thresholds must be derived from the active requirement text,
// not maintained as a second hand-written policy. First regression case:
// 3 distinct keys vs the stale 11 distinct keys Provider-correlation clause.
const precoolId = 'routecodex-precool-observation-and-healthy-alternative';
const precool = requirements.get(precoolId);
if (!precool || precool.status !== 'active') {
  fail(`cannot verify ${precoolId} thresholds because its latest ledger entry is not active`);
} else {
  const keyCountMatch = precool.text.match(/连续\s*(\d+)\s*个不同\s*key/u);
  if (!keyCountMatch) {
    fail(`${precoolId}: active ledger text does not declare a Provider-correlation distinct-key threshold`);
  } else {
    const expected = Number(keyCountMatch[1]);
    const providerStageLines = [];
    for (const [surface, text] of surfaceTexts) {
      for (const line of text.split(/\r?\n/u)) {
        if (!/Provider-level\s+Stage\s+1/iu.test(line)) continue;
        providerStageLines.push({ surface, line });
        const counts = [...line.matchAll(/(\d+)\s+distinct\s+keys/giu)].map((match) => Number(match[1]));
        if (counts.length === 0) {
          fail(`${surface}: Provider-level Stage 1 clause must state the current ${expected} distinct keys threshold`);
        }
        for (const count of counts) {
          if (count !== expected) {
            fail(`${surface}: Provider-level Stage 1 clause says ${count} distinct keys, but active ${precoolId} requires ${expected}`);
          }
        }
      }
    }
    if (providerStageLines.length === 0) {
      fail(`no contract surface contains the Provider-level Stage 1 clause for ${expected} distinct keys`);
    }
  }

  const singleKeyMatch = precool.text.match(/均以连续([一二三四五六七八九十\d]+)次作为单\s*key/u);
  if (!singleKeyMatch) {
    fail(`${precoolId}: active ledger text does not declare a single-key consecutive-error threshold`);
  } else {
    const expected = parseCjkNumber(singleKeyMatch[1]);
    if (!Number.isFinite(expected)) {
      fail(`${precoolId}: cannot parse single-key consecutive-error threshold from ledger text`);
    } else {
      let matched = 0;
      for (const [surface, text] of surfaceTexts) {
        for (const line of text.split(/\r?\n/u)) {
          if (!/unified\s+\d+-consecutive-error\s+threshold/iu.test(line)) continue;
          matched += 1;
          const counts = [...line.matchAll(/unified\s+(\d+)-consecutive-error\s+threshold/giu)].map((match) => Number(match[1]));
          for (const count of counts) {
            if (count !== expected) {
              fail(`${surface}: unified consecutive-error threshold says ${count}, but active ${precoolId} requires ${expected}`);
            }
          }
        }
      }
      if (matched === 0) {
        fail(`no contract surface contains the unified ${expected}-consecutive-error threshold clause`);
      }
    }
  }
}

if (failures.length > 0) {
  console.error('[verify-agent-contract-drift] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log(`[verify-agent-contract-drift] ok (${versionAnchors.length} requirement version references, ${surfaces.length} contract surfaces)`);