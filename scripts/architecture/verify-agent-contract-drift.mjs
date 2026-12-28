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

// Provider health is governed by the active single-state/single-table contract.
// The contract surface must stay aligned with the ledger and must not retain
// retired score/stage/streak/cooldown clauses.
const precoolId = 'routecodex-precool-observation-and-healthy-alternative';
const precool = requirements.get(precoolId);
if (!precool || precool.status !== 'active') {
  fail(`cannot verify ${precoolId} single-state contract because its latest ledger entry is not active`);
} else {
  const contractMarkers = [
    ['four-state machine', /Healthy\s*\/\s*Cooling\s*\/\s*Probing\s*\/\s*Blocked/u],
    ['single disposition table', /V3_PROVIDER_FAILURE_DISPOSITION_TABLE/u],
    ['single health config switch', /provider\.health\.enabled/u],
  ];
  for (const [label, pattern] of contractMarkers) {
    if (!pattern.test(precool.text)) {
      fail(`${precoolId}: active ledger text is missing ${label}`);
    }
  }

  const contractSurface = 'docs/agent-routing/15-transparent-proxy-contract.md';
  const contractText = surfaceTexts.get(contractSurface) ?? read(contractSurface);
  for (const [label, pattern] of contractMarkers) {
    if (!pattern.test(contractText)) {
      fail(`${contractSurface}: missing ${label}`);
    }
  }

  const legacyHealthPatterns = [
    ['Provider-level Stage 1', /Provider-level\s+Stage\s+1/iu],
    ['Stage 2', /Stage\s*2/u],
    ['unified consecutive-error threshold', /unified\s+\d+-consecutive-error\s+threshold/iu],
    ['score_milli', /score_milli/u],
    ['ten responses within 120 seconds', /ten responses within 120 seconds/iu],
  ];
  for (const [surface, text] of surfaceTexts) {
    for (const [label, pattern] of legacyHealthPatterns) {
      if (pattern.test(text)) {
        fail(`${surface}: contains retired provider-health policy ${label}`);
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