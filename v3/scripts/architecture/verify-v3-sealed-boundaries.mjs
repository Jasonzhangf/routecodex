#!/usr/bin/env node
// Symbol- and source-level sealed-boundary gate.
//
// The gate parses Rust struct declarations after stripping comments/strings so
// sealed types cannot regress to public fields or public Deserialize, and it
// checks that documented ontology objects/relations are declared in the
// canonical ontology tables. It complements compiler privacy checks with
// red-fixture tested source checks.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const DEFAULT_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../..');
const MANIFEST = 'docs/architecture/v3-sealed-boundaries.json';

function normalize(relative) {
  return relative.split(path.sep).join('/');
}

function stripRustNoise(source) {
  const out = [];
  let i = 0;
  const n = source.length;
  const blank = (from, to) => {
    for (let k = from; k < to; k += 1) out.push(source[k] === '\n' ? '\n' : ' ');
  };
  const rawRegex = /(?:b|c)?r(#*)"/y;
  while (i < n) {
    if (source.startsWith('//', i)) {
      let end = source.indexOf('\n', i);
      if (end === -1) end = n;
      blank(i, end);
      i = end;
      continue;
    }
    if (source.startsWith('/*', i)) {
      let depth = 1;
      let end = i + 2;
      while (end < n && depth > 0) {
        if (source.startsWith('/*', end)) {
          depth += 1;
          end += 2;
        } else if (source.startsWith('*/', end)) {
          depth -= 1;
          end += 2;
        } else {
          end += 1;
        }
      }
      blank(i, Math.min(end, n));
      i = Math.min(end, n);
      continue;
    }
    rawRegex.lastIndex = i;
    const rawPrefix = rawRegex.exec(source);
    if (rawPrefix) {
      const hashes = rawPrefix[1];
      const close = `"${hashes}`;
      let end = source.indexOf(close, i + rawPrefix[0].length);
      end = end === -1 ? n : end + close.length;
      blank(i, end);
      i = end;
      continue;
    }
    if (source[i] === '"') {
      let end = i + 1;
      while (end < n) {
        if (source[end] === '\\') end += 2;
        else if (source[end] === '"') {
          end += 1;
          break;
        } else end += 1;
      }
      blank(i, Math.min(end, n));
      i = Math.min(end, n);
      continue;
    }
    if (source[i] === "'") {
      if (source[i + 1] === '\\') {
        let end = i + 2;
        while (end < n && source[end] !== "'") end += 1;
        end = Math.min(end + 1, n);
        blank(i, end);
        i = end;
        continue;
      }
      if (i + 2 < n && source[i + 2] === "'") {
        blank(i, i + 3);
        i += 3;
        continue;
      }
    }
    out.push(source[i]);
    i += 1;
  }
  return out.join('');
}

function collectRustFiles(root, relativeDir) {
  const files = [];
  const base = path.join(root, relativeDir);
  if (!fs.existsSync(base)) return files;
  const stack = [base];
  while (stack.length > 0) {
    const current = stack.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      if (entry.name === 'target' || entry.name === 'node_modules') continue;
      const absolute = path.join(current, entry.name);
      if (entry.isDirectory()) stack.push(absolute);
      else if (entry.name.endsWith('.rs')) files.push(absolute);
    }
  }
  return files.sort();
}

function matchingBrace(source, open) {
  let depth = 0;
  for (let i = open; i < source.length; i += 1) {
    if (source[i] === '{') depth += 1;
    else if (source[i] === '}') {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function splitFields(body) {
  const fields = [];
  let start = 0;
  let depth = 0;
  let angle = 0;
  for (let i = 0; i < body.length; i += 1) {
    const ch = body[i];
    if (ch === '(' || ch === '[' || ch === '{') depth += 1;
    else if (ch === ')' || ch === ']' || ch === '}') depth -= 1;
    else if (ch === '<') angle += 1;
    else if (ch === '>' && body[i - 1] !== '-') angle = Math.max(0, angle - 1);
    else if (ch === ',' && depth === 0 && angle === 0) {
      fields.push(body.slice(start, i));
      start = i + 1;
    }
  }
  fields.push(body.slice(start));
  return fields.map((field) => field.trim()).filter(Boolean);
}

function stripLeadingAttributes(field) {
  let text = field.trim();
  for (;;) {
    if (!text.startsWith('#[')) return text;
    let bracket = 0;
    let end = -1;
    for (let i = 0; i < text.length; i += 1) {
      if (text[i] === '[') bracket += 1;
      else if (text[i] === ']') {
        bracket -= 1;
        if (bracket === 0) {
          end = i + 1;
          break;
        }
      }
    }
    if (end === -1) return text;
    text = text.slice(end).trim();
  }
}

function structAttributes(source, structStart) {
  const before = source.slice(Math.max(0, structStart - 1200), structStart);
  const boundary = Math.max(
    before.lastIndexOf('\n}'),
    before.lastIndexOf('\n];'),
    before.lastIndexOf('\n;'),
  );
  return boundary >= 0 ? before.slice(boundary + 2) : before;
}

function parseStruct(stripped, name) {
  const re = new RegExp(`\\bstruct\\s+${name}\\b`, 'g');
  const match = re.exec(stripped);
  if (!match) return null;
  let cursor = re.lastIndex;
  while (cursor < stripped.length && /\s/.test(stripped[cursor])) cursor += 1;
  const attrs = structAttributes(stripped, match.index);
  if (stripped[cursor] === ';' || stripped[cursor] === '(') {
    return { fields: [], tupleBody: stripped[cursor] === '(' ? stripped.slice(cursor + 1, stripped.indexOf(')', cursor)) : '', attrs };
  }
  if (stripped[cursor] !== '{') return null;
  const end = matchingBrace(stripped, cursor);
  if (end === -1) return null;
  return { fields: splitFields(stripped.slice(cursor + 1, end)), attrs };
}

function extractQuotedLiterals(source, startMarker, endMarker) {
  const start = source.indexOf(startMarker);
  if (start === -1) return new Set();
  const end = source.indexOf(endMarker, start + startMarker.length);
  if (end === -1) return new Set();
  const literals = new Set();
  for (const match of source.slice(start, end).matchAll(/"([^"]+)"/g)) literals.add(match[1]);
  return literals;
}

function extractDocHeadings(root, relativeDoc, section) {
  const text = fs.readFileSync(path.join(root, relativeDoc), 'utf8');
  const start = text.indexOf(`\n## ${section}`);
  if (start === -1) return [];
  const next = text.indexOf('\n## ', start + 4);
  const block = text.slice(start, next === -1 ? text.length : next);
  return [...block.matchAll(/^###\s+`([^`]+)`/gm)].map((match) => match[1]);
}

export function verifyV3SealedBoundaries(root = DEFAULT_ROOT) {
  const failures = [];
  const manifestPath = path.join(root, MANIFEST);
  if (!fs.existsSync(manifestPath)) return [`missing ${MANIFEST}`];
  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  } catch (error) {
    return [`${MANIFEST}: invalid JSON (${error.message})`];
  }
  const entries = Array.isArray(manifest.sealedTypes) ? manifest.sealedTypes : [];
  if (entries.length === 0) failures.push(`${MANIFEST}: sealedTypes must not be empty`);

  const wanted = new Set(entries.map((entry) => entry.type));
  const files = collectRustFiles(root, 'v3/crates');
  const definitions = new Map();
  for (const absolute of files) {
    const relative = normalize(path.relative(root, absolute));
    const source = fs.readFileSync(absolute, 'utf8');
    const stripped = stripRustNoise(source);
    for (const match of stripped.matchAll(/\bstruct\s+([A-Za-z_][A-Za-z0-9_]*)\b/g)) {
      const name = match[1];
      if (!wanted.has(name)) continue;
      if (!definitions.has(name)) definitions.set(name, []);
      definitions.get(name).push({ relative, stripped });
    }
  }

  for (const entry of entries) {
    const name = entry.type;
    const owner = normalize(entry.owner || '');
    if (!name || !owner) {
      failures.push(`${MANIFEST}: sealed type entry requires type and owner`);
      continue;
    }
    const found = definitions.get(name) || [];
    if (found.length === 0) {
      failures.push(`${name}: SEALED_TYPE_MISSING (${owner})`);
      continue;
    }
    for (const definition of found) {
      if (!definition.relative.startsWith(`${owner}/`)) {
        failures.push(`${name}: SEALED_TYPE_WRONG_OWNER ${definition.relative} (expected ${owner})`);
      }
      const parsed = parseStruct(definition.stripped, name);
      if (!parsed) {
        failures.push(`${name}: SEALED_TYPE_UNPARSEABLE ${definition.relative}`);
        continue;
      }
      for (const field of parsed.fields) {
        const declaration = stripLeadingAttributes(field);
        if (/^pub\s+/.test(declaration)) {
          failures.push(`${name}: SEALED_PUBLIC_FIELD ${definition.relative}: ${declaration.split('\n')[0]}`);
        }
      }
      if (parsed.tupleBody && /\bpub\s+/.test(parsed.tupleBody)) {
        failures.push(`${name}: SEALED_PUBLIC_TUPLE_FIELD ${definition.relative}`);
      }
      const derivesDeserialize = /derive\s*\([^)]*\bDeserialize\b/s.test(parsed.attrs);
      if (derivesDeserialize && !entry.allowDeserialize) {
        failures.push(`${name}: SEALED_PUBLIC_DESERIALIZE ${definition.relative}`);
      }
      if (!entry.allowDeserialize && !entry.rationale) {
        failures.push(`${name}: SEALED_RATIONALE_MISSING`);
      }
    }
  }

  const ontologySourcePath = path.join(root, manifest.ontologySource || '');
  if (!manifest.ontologySource || !fs.existsSync(ontologySourcePath)) {
    failures.push(`${MANIFEST}: missing ontologySource`);
  } else {
    const ontologySource = fs.readFileSync(ontologySourcePath, 'utf8');
    const declaredObjects = extractQuotedLiterals(ontologySource, 'pub const OBJECTS', '];');
    const declaredRelations = extractQuotedLiterals(ontologySource, 'pub const RELATIONS', '];');
    for (const doc of manifest.ontologyDocs || []) {
      if (!fs.existsSync(path.join(root, doc))) {
        failures.push(`${doc}: ONTOLOGY_DOC_MISSING`);
        continue;
      }
      for (const object of extractDocHeadings(root, doc, 'Objects')) {
        if (!declaredObjects.has(object)) failures.push(`${doc}: ONTOLOGY_DOC_OBJECT_MISSING ${object}`);
      }
      for (const relation of extractDocHeadings(root, doc, 'Relations')) {
        if (!declaredRelations.has(relation)) failures.push(`${doc}: ONTOLOGY_DOC_RELATION_MISSING ${relation}`);
      }
    }
  }
  return failures;
}

function makeFixtureRoot() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'v3-sealed-boundaries-'));
  fs.mkdirSync(path.join(root, 'docs/architecture'), { recursive: true });
  fs.mkdirSync(path.join(root, 'v3/crates/demo/src'), { recursive: true });
  fs.mkdirSync(path.join(root, 'v3/crates/routecodex-v3-config/src'), { recursive: true });
  fs.copyFileSync(path.join(DEFAULT_ROOT, MANIFEST), path.join(root, MANIFEST));
  fs.writeFileSync(path.join(root, 'docs/architecture/v3-protocol-mapping-ontology.md'),
    '# x\n## Objects\n### `v3.inbound.business_payload`\n## Relations\n### `inbound_routes_missing_conversion_to_chat_process`\n');
  fs.writeFileSync(path.join(root, 'docs/architecture/v3-route-cache-affinity-ontology.md'),
    '# x\n## Objects\n### `v3.target.route_affinity_binding`\n## Relations\n### `v3.relation.affinity_subordinate_to_health_and_tier`\n');
  fs.writeFileSync(path.join(root, 'docs/architecture/v3-nonblocking-observability-and-recovery-ontology.md'),
    '# x\n## Objects\n### `v3.observability.side_effect_record`\n## Relations\n### `v3.relation.observability_subordinate_to_business`\n');
  fs.writeFileSync(path.join(root, 'v3/crates/routecodex-v3-config/src/ontology.rs'), `
pub const OBJECTS: &[ObjectRule] = &[
  ObjectRule::new("v3.inbound.business_payload", "x", "s", "v", "o", false),
  ObjectRule::new("v3.target.route_affinity_binding", "x", "s", "v", "o", false),
  ObjectRule::new("v3.observability.side_effect_record", "x", "s", "v", "o", false),
];
pub const RELATIONS: &[RelationRule] = &[
  RelationRule { from: "a", relation: "inbound_routes_missing_conversion_to_chat_process", to: "b", cardinality: "0..1", direction: "forward" },
  RelationRule { from: "a", relation: "v3.relation.affinity_subordinate_to_health_and_tier", to: "b", cardinality: "0..1", direction: "subordinate" },
  RelationRule { from: "a", relation: "v3.relation.observability_subordinate_to_business", to: "b", cardinality: "0..*", direction: "advisory" },
];
`);
  const manifest = JSON.parse(fs.readFileSync(path.join(root, MANIFEST), 'utf8'));
  manifest.sealedTypes = manifest.sealedTypes.map((entry) => ({
    ...entry,
    owner: 'v3/crates/demo/src',
  }));
  fs.writeFileSync(path.join(root, MANIFEST), JSON.stringify(manifest, null, 2));
  for (const entry of manifest.sealedTypes) {
    const deserialize = entry.allowDeserialize ? ', Serialize, Deserialize' : '';
    fs.writeFileSync(path.join(root, 'v3/crates/demo/src/lib.rs'),
      `${fs.existsSync(path.join(root, 'v3/crates/demo/src/lib.rs')) ? fs.readFileSync(path.join(root, 'v3/crates/demo/src/lib.rs'), 'utf8') : ''}
#[derive(Debug, Clone${deserialize})]
pub struct ${entry.type} {
    sealed: String,
}
`);
  }
  return root;
}

function runRedFixtures() {
  const cases = [];
  const root = makeFixtureRoot();
  try {
    cases.push(['baseline passes', verifyV3SealedBoundaries(root).length === 0]);
    const lib = path.join(root, 'v3/crates/demo/src/lib.rs');
    const original = fs.readFileSync(lib, 'utf8');
    fs.writeFileSync(lib, original.replace('    sealed: String,', '    pub sealed: String,'));
    cases.push(['public field rejected', verifyV3SealedBoundaries(root).some((f) => f.includes('SEALED_PUBLIC_FIELD'))]);
    fs.writeFileSync(lib, original.replace(
      '#[derive(Debug, Clone)]\npub struct V3DispatchAuthorization',
      '#[derive(Debug, Clone, Deserialize)]\npub struct V3DispatchAuthorization',
    ));
    cases.push(['public Deserialize rejected', verifyV3SealedBoundaries(root).some((f) => f.includes('SEALED_PUBLIC_DESERIALIZE'))]);
    fs.writeFileSync(lib, original);
    const doc = path.join(root, 'docs/architecture/v3-protocol-mapping-ontology.md');
    fs.writeFileSync(
      doc,
      fs.readFileSync(doc, 'utf8').replace('## Relations', '### `v3.missing.object`\n## Relations'),
    );
    cases.push(['missing documented object rejected', verifyV3SealedBoundaries(root).some((f) => f.includes('ONTOLOGY_DOC_OBJECT_MISSING'))]);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
  const failed = cases.filter(([, ok]) => !ok).map(([name]) => name);
  if (failed.length) {
    console.error(`[v3-sealed-boundaries-red-fixtures] failed: ${failed.join(', ')}`);
    process.exit(1);
  }
  console.log(`[v3-sealed-boundaries-red-fixtures] ok (${cases.length} fixtures)`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.includes('--red-fixtures')) {
    runRedFixtures();
  } else {
    const failures = verifyV3SealedBoundaries();
    if (failures.length > 0) {
      console.error('[verify:v3-sealed-boundaries] failed');
      for (const failure of failures.slice(0, 120)) console.error(`- ${failure}`);
      if (failures.length > 120) console.error(`- ... ${failures.length - 120} more`);
      process.exit(1);
    }
    console.log('[verify:v3-sealed-boundaries] ok');
    console.log('- sealed types: checked public fields and Deserialize boundaries');
    console.log('- ontology docs: checked documented objects/relations against canonical tables');
  }
}
