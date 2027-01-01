#!/usr/bin/env node
// V3 AppSDK schematic chip netlist, @table:chips registry, shared L0 reuse,
// and @chip:circuit-pure zero-branch hard gate.
//
// Self-contained Node implementation mirroring AppSDK `chip-netlist.py build
// --strict --require-registry --enforce-reuse --enforce-zero-branch`, plus
// RouteCodex V3 monotonic governance floors (`circuit_pure_files >= 35`,
// `reused_step_fns >= 5`, `L0 chips >= 5`, `single_chip_circuits == 0`).

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SKIP_DIRS = new Set([
  '.git',
  'target',
  'node_modules',
  'dist',
  'build',
  'out',
  '.next',
  '.turbo',
  'coverage',
  '__pycache__',
  '.appsdk-control',
  '.ha-scratch',
]);

const SCAN_EXTS = new Set(['.rs', '.ts', '.tsx', '.mts', '.cts', '.js', '.mjs', '.cjs']);
const TEST_PATH_HINTS = ['/tests/', '/__tests__/', '_test.rs', '.test.', '.spec.', '/fixtures/'];

function toPosix(relPath) {
  return relPath.split(path.sep).join('/');
}

function isTestPath(relPath) {
  const norm = `/${toPosix(relPath)}`;
  if (TEST_PATH_HINTS.some((hint) => norm.includes(hint))) return true;
  const base = path.basename(relPath);
  return base.startsWith('test_') || base.startsWith('test-');
}

export function collectSourceFiles(root, includeTests = false) {
  const files = [];
  function walk(dir) {
    const entries = fs.readdirSync(dir, { withFileTypes: true });
    entries.sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      if (entry.isDirectory()) {
        if (SKIP_DIRS.has(entry.name) || entry.name.startsWith('.')) continue;
        if (dir === root && entry.name === 'v4' && fs.existsSync(path.join(root, 'v3'))) continue;
        walk(path.join(dir, entry.name));
        continue;
      }
      const ext = path.extname(entry.name);
      if (!SCAN_EXTS.has(ext)) continue;
      const fullPath = path.join(dir, entry.name);
      const rel = toPosix(path.relative(root, fullPath));
      if (!includeTests && isTestPath(rel)) continue;
      files.push(fullPath);
    }
  }
  walk(root);
  return files;
}

function isIdentContinue(ch) {
  return Boolean(ch) && /[A-Za-z0-9_]/u.test(ch);
}

function isIdentStart(ch) {
  return Boolean(ch) && /[A-Za-z_]/u.test(ch);
}

class SourceScanner {
  constructor(text, isRust) {
    this.text = text;
    this.n = text.length;
    this.isRust = isRust;
    this.lineStarts = [0];
    for (let i = 0; i < text.length; i += 1) {
      if (text[i] === '\n') this.lineStarts.push(i + 1);
    }
  }

  lineOf(pos) {
    let lo = 0;
    let hi = this.lineStarts.length - 1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      if (this.lineStarts[mid] <= pos) lo = mid + 1;
      else hi = mid - 1;
    }
    return hi + 1;
  }

  skipRustRawString(pos) {
    let cur = pos;
    if (this.text.startsWith('br', cur)) cur += 2;
    else if (this.text[cur] === 'r') cur += 1;
    else return null;
    let hashes = 0;
    while (cur < this.n && this.text[cur] === '#') {
      hashes += 1;
      cur += 1;
    }
    if (cur >= this.n || this.text[cur] !== '"') return null;
    cur += 1;
    const closing = `"${'#'.repeat(hashes)}`;
    const end = this.text.indexOf(closing, cur);
    return end === -1 ? this.n : end + closing.length;
  }

  skipQuoted(pos, quote) {
    let cur = pos + 1;
    while (cur < this.n) {
      const ch = this.text[cur];
      if (ch === '\\') {
        cur += 2;
        continue;
      }
      if (ch === quote) return cur + 1;
      cur += 1;
    }
    return this.n;
  }

  skipRustLifetimeOrChar(pos) {
    if (pos + 1 >= this.n) return pos + 1;
    if (this.text[pos + 1] === '\\') return this.skipQuoted(pos, "'");
    if (pos + 2 < this.n && this.text[pos + 2] === "'") return pos + 3;
    return pos + 1;
  }

  advanceCode(pos) {
    if (pos >= this.n) return this.n;
    if (this.text.startsWith('//', pos)) {
      const nl = this.text.indexOf('\n', pos);
      return nl === -1 ? this.n : nl + 1;
    }
    if (this.text.startsWith('/*', pos)) {
      const end = this.text.indexOf('*/', pos + 2);
      return end === -1 ? this.n : end + 2;
    }
    const ch = this.text[pos];
    if (ch === '"') return this.skipQuoted(pos, '"');
    if (!this.isRust && (ch === "'" || ch === '`')) return this.skipQuoted(pos, ch);
    if (this.isRust && ch === "'") return this.skipRustLifetimeOrChar(pos);
    if (this.isRust && (ch === 'r' || this.text.startsWith('br', pos))) {
      const prev = pos > 0 ? this.text[pos - 1] : ' ';
      if (!isIdentContinue(prev)) {
        const rawEnd = this.skipRustRawString(pos);
        if (rawEnd !== null) return rawEnd;
      }
    }
    return pos + 1;
  }

  findMatching(openPos, openCh, closeCh) {
    let depth = 0;
    let pos = openPos;
    while (pos < this.n) {
      const nxt = this.advanceCode(pos);
      if (nxt !== pos + 1) {
        pos = nxt;
        continue;
      }
      const ch = this.text[pos];
      if (ch === openCh) depth += 1;
      else if (ch === closeCh) {
        depth -= 1;
        if (depth === 0) return pos;
      }
      pos += 1;
    }
    return -1;
  }

  splitTopLevel(start, end) {
    const parts = [];
    let depthParen = 0;
    let depthBrack = 0;
    let depthBrace = 0;
    let segStart = start;
    let pos = start;
    while (pos < end) {
      const nxt = this.advanceCode(pos);
      if (nxt !== pos + 1) {
        pos = nxt;
        continue;
      }
      const ch = this.text[pos];
      if (ch === '(') depthParen += 1;
      else if (ch === ')') depthParen = Math.max(0, depthParen - 1);
      else if (ch === '[') depthBrack += 1;
      else if (ch === ']') depthBrack = Math.max(0, depthBrack - 1);
      else if (ch === '{') depthBrace += 1;
      else if (ch === '}') depthBrace = Math.max(0, depthBrace - 1);
      else if (ch === ',' && depthParen === 0 && depthBrack === 0 && depthBrace === 0) {
        const piece = this.text.slice(segStart, pos).trim();
        if (piece) parts.push(piece);
        segStart = pos + 1;
      }
      pos += 1;
    }
    const tail = this.text.slice(segStart, end).trim();
    if (tail) parts.push(tail);
    return parts;
  }
}

function unquoteLiteral(raw) {
  const expr = raw.trim();
  if (expr.length >= 2 && expr[0] === expr[expr.length - 1] && ['"', "'", '`'].includes(expr[0])) {
    return expr.slice(1, -1);
  }
  if (expr.startsWith('r#') && expr.includes('"')) {
    const first = expr.indexOf('"');
    const last = expr.lastIndexOf('"');
    if (last > first) return expr.slice(first + 1, last);
  }
  return expr;
}

function cleanEffect(raw) {
  let expr = raw.trim();
  for (const prefix of ['pipeline_runtime::ontology::Effect::', 'Effect::', 'ChipEffect::']) {
    if (expr.startsWith(prefix)) expr = expr.slice(prefix.length);
  }
  return unquoteLiteral(expr);
}

function cleanStepFn(raw) {
  const expr = raw.trim();
  if (expr.length > 96) {
    return `${expr.split('\n')[0].trim().slice(0, 93)}...`;
  }
  return expr.replace(/\s+/gu, ' ');
}

function extractBalancedGenericArg0(text, markerRe) {
  const m = markerRe.exec(text);
  if (!m) return null;
  let i = m.index + m[0].length;
  let depth = 1;
  const chars = [];
  while (i < text.length && depth > 0) {
    const ch = text[i];
    if (ch === '<') {
      depth += 1;
      chars.push(ch);
    } else if (ch === '>') {
      depth -= 1;
      if (depth === 0) break;
      chars.push(ch);
    } else if (ch === ',' && depth === 1) {
      break;
    } else if (ch === '(' && depth === 1) {
      chars.push(ch);
      let j = i + 1;
      while (j < text.length && text[j] !== ')') {
        chars.push(text[j]);
        j += 1;
      }
      if (j < text.length) {
        chars.push(')');
        i = j;
      }
    } else {
      chars.push(ch);
    }
    i += 1;
  }
  const val = chars.join('').trim();
  return val || null;
}

const RUST_BIND_RE = /StaticChain\s*::\s*bind_chips\s*\(/gu;
const RUST_FN_SIG_RE =
  /(?:#\[compile_chips(?:\([^)]*\))?\]\s*)?(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<[^>]*>)?\s*\(([^)]*)\)\s*->\s*([^\n{;]+)/gsu;
const RUST_GENERIC_RET_RE = /(?:CompositeChip|StaticChain)\s*<\s*/u;
const RUST_CHIP_RE = /(?:Chip|ChipDef)\s*::\s*new\s*\(/gu;
const SEALED_CONST_RE =
  /(?:pub\s+)?const\s+([A-Z0-9_]*(?:CHIP_ID|CHIP_VERSION))\s*:\s*&str\s*=\s*"([^"]+)"/gu;
const SEALED_CALL_RE = /load_from_sealed_catalog\s*\(\s*"([^"]+)"/gu;
const SEALED_HOST_NEW_RE = /SealedChipHost\s*::\s*new\s*\(\s*([^,)]+)\s*,\s*([^)]+)\s*\)/gu;

function inferColdInput(headerText) {
  const arg0 = extractBalancedGenericArg0(headerText, RUST_GENERIC_RET_RE);
  if (arg0 !== null) return arg0 === '()' ? '()' : arg0;
  const m = /:\s*&(?:mut\s+)?(?:'[a-zA-Z_]+\s+)?([A-Za-z0-9_:]+(?:<[^>()]+>)?)/u.exec(headerText);
  return m ? m[1].trim() : '()';
}

function parseRustChips(arrayExpr) {
  const scanner = new SourceScanner(arrayExpr, true);
  const chips = [];
  let pos = 0;
  while (pos < arrayExpr.length) {
    RUST_CHIP_RE.lastIndex = pos;
    const m = RUST_CHIP_RE.exec(arrayExpr);
    if (!m) break;
    const openParen = m.index + m[0].length - 1;
    const closeParen = scanner.findMatching(openParen, '(', ')');
    if (closeParen === -1) break;
    const args = scanner.splitTopLevel(openParen + 1, closeParen);
    if (args.length >= 5) {
      chips.push({
        id: unquoteLiteral(args[0]),
        in_port: unquoteLiteral(args[1]),
        out_port: unquoteLiteral(args[2]),
        effect: cleanEffect(args[3]),
        step_fn: cleanStepFn(args[4]),
      });
    }
    pos = closeParen + 1;
  }
  return chips;
}

function extractTablesFromFiles(root, files) {
  const tables = {
    objects: [],
    relations: [],
    transitions: [],
    permissions: [],
    protocols: [],
    routes: [],
    decisions: [],
    events: [],
    chips: [],
  };
  const tagRe = /^\s*\/\/\s*@table:([a-z_]+)\b(.*)$/u;
  const kvRe = /([A-Za-z_][A-Za-z0-9_]*)\s*=\s*([^\s,]+)/gu;
  const chipRowRe = /ChipRegistryRow\s*\{([^}]*)\}/gsu;
  const fieldStrRe = /([a-z_]+)\s*:\s*"([^"]*)"/gu;

  for (const fpath of files) {
    const rel = toPosix(path.relative(root, fpath));
    const text = fs.readFileSync(fpath, 'utf8');
    const scanner = new SourceScanner(text, fpath.endsWith('.rs'));
    const lines = text.split('\n');
    for (let idx = 0; idx < lines.length; idx += 1) {
      const m = tagRe.exec(lines[idx]);
      if (!m) continue;
      const kind = m[1];
      if (!Object.prototype.hasOwnProperty.call(tables, kind)) continue;
      const tail = m[2].trim();
      const kvs = {};
      for (const km of tail.matchAll(kvRe)) {
        kvs[km[1]] = km[2].replace(/^['"]|['"]$/gu, '');
      }
      if (kind === 'chips') {
        const startOffset = scanner.lineStarts[idx] ?? 0;
        chipRowRe.lastIndex = startOffset;
        let rm;
        while ((rm = chipRowRe.exec(text)) !== null) {
          const fields = {};
          for (const fm of rm[1].matchAll(fieldStrRe)) {
            fields[fm[1]] = fm[2];
          }
          const rowLine = scanner.lineOf(rm.index);
          tables.chips.push({
            ChipId: fields.chip_id ?? '',
            Tier: fields.tier ?? '',
            ColdPolicy: fields.cold_policy ?? '',
            InPort: fields.in_port ?? '',
            OutPort: fields.out_port ?? '',
            Effect: fields.effect ?? '',
            Owner: fields.owner ?? kvs.module ?? '',
            SealedRef: fields.sealed_ref ?? '',
            Source: `${rel}:${rowLine}`,
            file: rel,
            line: rowLine,
          });
        }
      } else {
        const objName = kvs.object || kvs.name || tail || `${kind}@${rel}:${idx + 1}`;
        tables[kind].push({
          name: objName,
          Object: objName,
          _module: kvs.module ?? '',
          Source: `${rel}:${idx + 1}`,
          file: rel,
          line: idx + 1,
        });
      }
    }
  }
  return tables;
}

function extractCircuitsFromFile(root, fpath) {
  const rel = toPosix(path.relative(root, fpath));
  const text = fs.readFileSync(fpath, 'utf8');
  const isRust = fpath.endsWith('.rs');
  const scanner = new SourceScanner(text, isRust);
  const circuits = [];
  const sealedRefs = [];
  const constValues = new Map();

  for (const m of text.matchAll(SEALED_CONST_RE)) {
    const sym = m[1];
    const val = m[2];
    constValues.set(sym, val);
    if (sym.endsWith('CHIP_ID')) {
      sealedRefs.push({
        kind: 'constant',
        symbol: sym,
        chip_id: val,
        file: rel,
        line: scanner.lineOf(m.index),
      });
    }
  }
  for (const m of text.matchAll(SEALED_CALL_RE)) {
    sealedRefs.push({
      kind: 'catalog_load',
      symbol: 'load_from_sealed_catalog',
      chip_id: m[1],
      file: rel,
      line: scanner.lineOf(m.index),
    });
  }
  for (const m of text.matchAll(SEALED_HOST_NEW_RE)) {
    const idExpr = unquoteLiteral(m[1]);
    const verExpr = unquoteLiteral(m[2]);
    const chipId = constValues.get(idExpr) ?? idExpr;
    const chipVer = constValues.get(verExpr) ?? verExpr;
    const label = chipVer && chipVer !== chipId ? `${chipId}@${chipVer}` : chipId;
    sealedRefs.push({
      kind: 'sealed_host',
      symbol: 'SealedChipHost::new',
      chip_id: label,
      file: rel,
      line: scanner.lineOf(m.index),
    });
  }

  if (isRust) {
    const fnHeaders = [];
    for (const fm of text.matchAll(RUST_FN_SIG_RE)) {
      fnHeaders.push({
        start: fm.index,
        fnName: fm[1],
        header: fm[0],
        compiled: fm[0].includes('compile_chips'),
      });
    }
    let pos = 0;
    while (pos < text.length) {
      RUST_BIND_RE.lastIndex = pos;
      const m = RUST_BIND_RE.exec(text);
      if (!m) break;
      const openParen = m.index + m[0].length - 1;
      const closeParen = scanner.findMatching(openParen, '(', ')');
      if (closeParen === -1) break;
      const args = scanner.splitTopLevel(openParen + 1, closeParen);
      if (args.length >= 4) {
        const circuitId = unquoteLiteral(args[0]);
        const entryPort = unquoteLiteral(args[1]);
        const exitPort = unquoteLiteral(args[2]);
        const chips = parseRustChips(args[3]);
        let fnName = circuitId;
        let headerText = '';
        let compiled = false;
        for (const h of fnHeaders) {
          if (h.start <= m.index) {
            fnName = h.fnName;
            headerText = h.header;
            compiled = h.compiled;
          } else {
            break;
          }
        }
        const bodySnippet = text.slice(m.index, closeParen + 1);
        const wasmCalls = [];
        if (
          text.includes('SealedChipHost')
          || text.includes('load_from_sealed_catalog')
          || bodySnippet.includes('SEALED_')
        ) {
          for (const sr of sealedRefs) {
            if (!wasmCalls.includes(sr.chip_id)) wasmCalls.push(sr.chip_id);
          }
        }
        circuits.push({
          id: circuitId,
          language: 'rust',
          file: rel,
          line: scanner.lineOf(m.index),
          fn: fnName,
          compiled_macro: compiled,
          cold_input: inferColdInput(headerText),
          entry_port: entryPort,
          exit_port: exitPort,
          chips,
          wasm_calls: wasmCalls,
        });
      }
      pos = closeParen + 1;
    }
  }
  return { circuits, sealedRefs };
}

function validateCircuitTopology(circuit) {
  const { chips, id: cid, entry_port: entry, exit_port: exitP } = circuit;
  const errors = [];
  if (chips.length === 0) {
    errors.push({ circuit: cid, kind: 'EMPTY_CIRCUIT', detail: 'circuit declares 0 chips' });
    return errors;
  }
  const producers = new Map();
  chips.forEach((ch, idx) => {
    const arr = producers.get(ch.out_port) ?? [];
    arr.push(idx);
    producers.set(ch.out_port, arr);
  });

  const adj = new Map();
  const indeg = new Array(chips.length).fill(0);
  chips.forEach((ch, idx) => {
    const inP = ch.in_port;
    if (inP === entry) {
      // wired from circuit entry
    } else if (producers.has(inP)) {
      for (const prevIdx of producers.get(inP)) {
        const list = adj.get(prevIdx) ?? [];
        list.push(idx);
        adj.set(prevIdx, list);
        indeg[idx] += 1;
      }
    } else {
      errors.push({
        circuit: cid,
        kind: 'BROKEN_INPUT_WIRE',
        chip: ch.id,
        port: inP,
        detail: `chip '${ch.id}' expects input '${inP}' with no producer or circuit entry`,
      });
    }
  });

  const queue = [];
  for (let i = 0; i < chips.length; i += 1) {
    if (indeg[i] === 0) queue.push(i);
  }
  const order = [];
  while (queue.length > 0) {
    const u = queue.shift();
    order.push(chips[u].id);
    for (const v of adj.get(u) ?? []) {
      indeg[v] -= 1;
      if (indeg[v] === 0) queue.push(v);
    }
  }
  if (order.length !== chips.length) {
    const cycleNodes = chips.filter((_, idx) => indeg[idx] > 0).map((c) => c.id);
    errors.push({
      circuit: cid,
      kind: 'CYCLE_DETECTED',
      chips: cycleNodes,
      detail: `cycle in circuit '${cid}' involving [${cycleNodes.join(', ')}]`,
    });
  }
  if (exitP && !producers.has(exitP)) {
    errors.push({
      circuit: cid,
      kind: 'MISSING_EXIT_WIRE',
      port: exitP,
      detail: `circuit '${cid}' exit port '${exitP}' is never produced`,
    });
  }
  return errors;
}

function normalizeChipRegistry(rows) {
  return rows
    .map((row) => ({
      chip_id: String(row.ChipId ?? '').trim(),
      tier: String(row.Tier ?? '').trim().toUpperCase(),
      cold_policy: String(row.ColdPolicy ?? '').trim(),
      in_port: String(row.InPort ?? '').trim(),
      out_port: String(row.OutPort ?? '').trim(),
      effect: String(row.Effect ?? '').trim(),
      owner: String(row.Owner ?? '').trim(),
      sealed_ref: String(row.SealedRef ?? '').trim(),
      file: row.file ?? '',
      line: row.line ?? 0,
    }))
    .filter((row) => row.chip_id.length > 0)
    .sort((a, b) => a.tier.localeCompare(b.tier) || a.chip_id.localeCompare(b.chip_id));
}

function computeRegistryAndReuse(circuits, tables, sealedRefs, chipRegistry) {
  const registryErrors = [];
  const reuseErrors = [];
  const stepFnCircuits = new Map();
  const chipIdCircuits = new Map();
  const refToCircuits = new Map();
  const singleChipCircuits = [];

  const addSet = (map, key, val) => {
    if (!key) return;
    let s = map.get(key);
    if (!s) {
      s = new Set();
      map.set(key, s);
    }
    s.add(val);
  };

  const circuitIds = new Set(circuits.map((c) => c.id));
  const sealedIds = new Set();
  for (const sr of sealedRefs) {
    if (sr.chip_id) {
      sealedIds.add(sr.chip_id);
      sealedIds.add(sr.chip_id.split('@')[0]);
    }
  }

  for (const c of circuits) {
    if (c.chips.length === 1) {
      singleChipCircuits.push(c.id);
      reuseErrors.push({
        circuit: c.id,
        file: c.file,
        line: c.line,
        kind: 'SINGLE_CHIP_SHELL',
        detail: `circuit '${c.id}' wraps only 1 chip; call the pure function directly or compose shared L0 chips`,
      });
    }
    for (const ch of c.chips) {
      if (ch.step_fn) {
        addSet(stepFnCircuits, ch.step_fn, c.id);
        addSet(refToCircuits, ch.step_fn, c.id);
        const leaf = ch.step_fn.split('::').pop();
        addSet(refToCircuits, leaf, c.id);
      }
      if (ch.id) {
        addSet(chipIdCircuits, ch.id, c.id);
        addSet(refToCircuits, ch.id, c.id);
      }
    }
    for (const wc of c.wasm_calls ?? []) {
      addSet(refToCircuits, wc, c.id);
      addSet(refToCircuits, wc.split('@')[0], c.id);
    }
  }

  if (chipRegistry.length === 0) {
    registryErrors.push({
      kind: 'MISSING_CHIP_REGISTRY',
      detail: 'no @table:chips registry declarations found',
    });
  }
  if ((tables.objects ?? []).length === 0) {
    registryErrors.push({
      kind: 'MISSING_OBJECTS_TABLE',
      detail: 'no @table:objects ontology declarations found',
    });
  }

  const tierCounts = { L0: 0, L1: 0, L2: 0 };
  const l0ReuseFanin = {};
  const seenReg = new Map();

  for (const reg of chipRegistry) {
    const rid = reg.chip_id;
    const tier = reg.tier;
    if (seenReg.has(rid)) {
      registryErrors.push({
        kind: 'DUPLICATE_REGISTERED_CHIP',
        chip_id: rid,
        file: reg.file,
        line: reg.line,
        detail: `chip '${rid}' is registered more than once in @table:chips`,
      });
    } else {
      seenReg.set(rid, reg);
    }

    if (!Object.prototype.hasOwnProperty.call(tierCounts, tier)) {
      registryErrors.push({
        kind: 'INVALID_CHIP_TIER',
        chip_id: rid,
        tier,
        detail: `chip '${rid}' has invalid tier '${tier}' (expected L0, L1, or L2)`,
      });
    } else {
      tierCounts[tier] += 1;
    }

    const sealedBase = reg.sealed_ref ? reg.sealed_ref.split('@')[0] : '';
    const fanin = new Set(refToCircuits.get(rid) ?? []);
    if (sealedBase) {
      for (const cid of refToCircuits.get(sealedBase) ?? []) fanin.add(cid);
      for (const cid of refToCircuits.get(reg.sealed_ref) ?? []) fanin.add(cid);
    }

    const isAlive =
      circuitIds.has(rid)
      || fanin.size > 0
      || sealedIds.has(rid)
      || (Boolean(sealedBase) && sealedIds.has(sealedBase));
    if (!isAlive) {
      registryErrors.push({
        kind: 'DEAD_REGISTERED_CHIP',
        chip_id: rid,
        file: reg.file,
        line: reg.line,
        detail: `registered chip '${rid}' has no matching circuit, step, or sealed reference`,
      });
    }

    if (tier === 'L0') {
      const sortedFanin = [...fanin].sort();
      l0ReuseFanin[rid] = sortedFanin;
      const cold = reg.cold_policy;
      if ((!cold || cold === '()') && cold.toLowerCase() !== 'stateless') {
        reuseErrors.push({
          kind: 'L0_EMPTY_COLD_POLICY',
          chip_id: rid,
          file: reg.file,
          line: reg.line,
          detail: `L0 chip '${rid}' must declare a typed cold policy table`,
        });
      }
      if (sortedFanin.length < 2) {
        reuseErrors.push({
          kind: 'UNDERUSED_L0_CHIP',
          chip_id: rid,
          fanin: sortedFanin.length,
          circuits: sortedFanin,
          detail: `L0 chip '${rid}' is reused by ${sortedFanin.length} circuit(s); minimum fan-in is 2`,
        });
      }
    }
  }

  for (const cid of [...circuitIds].sort()) {
    if (!seenReg.has(cid)) {
      registryErrors.push({
        kind: 'UNREGISTERED_CHIP',
        chip_id: cid,
        detail: `circuit '${cid}' is not registered in @table:chips`,
      });
    }
  }

  let reusedStepFns = 0;
  for (const s of stepFnCircuits.values()) {
    if (s.size >= 2) reusedStepFns += 1;
  }
  let reusedChipIds = 0;
  for (const s of chipIdCircuits.values()) {
    if (s.size >= 2) reusedChipIds += 1;
  }

  return {
    reuseMetrics: {
      total_circuits: circuits.length,
      total_chips: circuits.reduce((acc, c) => acc + c.chips.length, 0),
      unique_step_fns: stepFnCircuits.size,
      reused_step_fns: reusedStepFns,
      reused_chip_ids: reusedChipIds,
      single_chip_circuits: singleChipCircuits.sort(),
      registered_chips: chipRegistry.length,
      tier_counts: tierCounts,
      l0_reuse_fanin: l0ReuseFanin,
    },
    registryErrors,
    reuseErrors,
  };
}

const CIRCUIT_PURE_MARKER_RE = /(?:\/\/|\/\*)\s*@chip:circuit-pure\b/u;
const CFG_TEST_ATTR_RE = /^#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/u;

export function scanZeroBranchViolations(root, files) {
  const pureFiles = [];
  const errors = [];
  for (const fpath of files) {
    const text = fs.readFileSync(fpath, 'utf8');
    if (!CIRCUIT_PURE_MARKER_RE.test(text)) continue;
    const rel = toPosix(path.relative(root, fpath));
    pureFiles.push(rel);
    const isRust = fpath.endsWith('.rs');
    const scanner = new SourceScanner(text, isRust);
    const n = text.length;
    let pos = 0;
    let prevToken = '';
    while (pos < n) {
      if (isRust && text[pos] === '#') {
        const mCfg = CFG_TEST_ATTR_RE.exec(text.slice(pos));
        if (mCfg) {
          let cur = pos + mCfg[0].length;
          while (cur < n) {
            const nxt = scanner.advanceCode(cur);
            if (nxt !== cur + 1) {
              cur = nxt;
              continue;
            }
            if (text[cur] === '{') {
              const endBrace = scanner.findMatching(cur, '{', '}');
              cur = endBrace === -1 ? n : endBrace + 1;
              break;
            }
            if (text[cur] === ';') {
              cur += 1;
              break;
            }
            cur += 1;
          }
          pos = cur;
          prevToken = '';
          continue;
        }
      }
      const nxt = scanner.advanceCode(pos);
      if (nxt !== pos + 1) {
        pos = nxt;
        continue;
      }
      const ch = text[pos];
      if (isIdentStart(ch)) {
        let end = pos + 1;
        while (end < n && isIdentContinue(text[end])) end += 1;
        const tok = text.slice(pos, end);
        const prev = pos > 0 ? text[pos - 1] : ' ';
        if ((tok === 'if' || tok === 'match') && prev !== '.') {
          const line = scanner.lineOf(pos);
          errors.push({
            kind: 'HANDWRITTEN_BRANCH_IN_CHIP',
            file: rel,
            line,
            keyword: tok,
            detail: `@chip:circuit-pure file '${rel}:${line}' contains handwritten '${tok}' branch; replace with @table:* + pipeline_runtime::operators`,
          });
        } else if (tok === 'let' && prevToken === 'while') {
          const line = scanner.lineOf(pos);
          errors.push({
            kind: 'HANDWRITTEN_BRANCH_IN_CHIP',
            file: rel,
            line,
            keyword: 'while let',
            detail: `@chip:circuit-pure file '${rel}:${line}' contains handwritten 'while let' conditional loop; replace with declarative fold/table operators`,
          });
        }
        prevToken = tok;
        pos = end;
        continue;
      }
      if (!/\s/u.test(ch)) prevToken = '';
      pos += 1;
    }
  }
  pureFiles.sort();
  return { pureFiles, errors };
}

export function buildChipNetlist(root, options = {}) {
  const resolvedRoot = path.resolve(root);
  const files = collectSourceFiles(resolvedRoot, Boolean(options.includeTests));
  const tables = extractTablesFromFiles(resolvedRoot, files);
  const circuits = [];
  const sealedRefs = [];
  const topologyErrors = [];

  for (const fpath of files) {
    const extracted = extractCircuitsFromFile(resolvedRoot, fpath);
    for (const circ of extracted.circuits) {
      topologyErrors.push(...validateCircuitTopology(circ));
      circuits.push(circ);
    }
    sealedRefs.push(...extracted.sealedRefs);
  }

  const chipRegistry = normalizeChipRegistry(tables.chips ?? []);
  const { reuseMetrics, registryErrors, reuseErrors } = computeRegistryAndReuse(
    circuits,
    tables,
    sealedRefs,
    chipRegistry,
  );
  const { pureFiles: circuitPureFiles, errors: zeroBranchErrors } = scanZeroBranchViolations(
    resolvedRoot,
    files,
  );

  const minPureFiles = options.minPureFiles ?? 35;
  const minReusedSteps = options.minReusedSteps ?? 5;
  const minL0Chips = options.minL0Chips ?? 5;
  const ratchetErrors = [];

  if (circuitPureFiles.length < minPureFiles) {
    ratchetErrors.push({
      kind: 'CIRCUIT_PURE_RATCHET_REGRESSION',
      detail: `expected at least ${minPureFiles} @chip:circuit-pure files, found ${circuitPureFiles.length}`,
    });
  }
  if (reuseMetrics.reused_step_fns < minReusedSteps) {
    ratchetErrors.push({
      kind: 'REUSED_STEP_FN_RATCHET_REGRESSION',
      detail: `expected at least ${minReusedSteps} shared step functions (fan-in >= 2), found ${reuseMetrics.reused_step_fns}`,
    });
  }
  if ((reuseMetrics.tier_counts.L0 ?? 0) < minL0Chips) {
    ratchetErrors.push({
      kind: 'L0_TIER_RATCHET_REGRESSION',
      detail: `expected at least ${minL0Chips} registered L0 shared operator chips, found ${reuseMetrics.tier_counts.L0 ?? 0}`,
    });
  }

  return {
    repo_root: resolvedRoot,
    chip_registry: chipRegistry,
    reuse_metrics: reuseMetrics,
    circuit_pure_files: circuitPureFiles,
    circuits,
    sealed_refs: sealedRefs,
    topology_errors: topologyErrors,
    registry_errors: registryErrors,
    reuse_errors: reuseErrors,
    zero_branch_errors: zeroBranchErrors,
    ratchet_errors: ratchetErrors,
    summary: {
      files_scanned: files.length,
      circuits: circuits.length,
      chips: reuseMetrics.total_chips,
      registered_chips: chipRegistry.length,
      l0_chips: reuseMetrics.tier_counts.L0 ?? 0,
      circuit_pure_files: circuitPureFiles.length,
      reused_step_fns: reuseMetrics.reused_step_fns,
      single_chip_circuits: reuseMetrics.single_chip_circuits.length,
      topology_errors: topologyErrors.length,
      registry_errors: registryErrors.length,
      reuse_errors: reuseErrors.length,
      zero_branch_errors: zeroBranchErrors.length,
      ratchet_errors: ratchetErrors.length,
    },
  };
}

function parseCliArgs(argv) {
  let root = null;
  let minPureFiles = 35;
  let minReusedSteps = 5;
  let minL0Chips = 5;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--root' && argv[i + 1]) {
      root = argv[i + 1];
      i += 1;
    } else if (argv[i] === '--min-pure-files' && argv[i + 1]) {
      minPureFiles = Number(argv[i + 1]);
      i += 1;
    } else if (argv[i] === '--min-reused-steps' && argv[i + 1]) {
      minReusedSteps = Number(argv[i + 1]);
      i += 1;
    } else if (argv[i] === '--min-l0-chips' && argv[i + 1]) {
      minL0Chips = Number(argv[i + 1]);
      i += 1;
    }
  }
  const installedV3Root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
  const defaultRoot = process.env.ROUTECODEX_V3_SOURCE_ROOT
    ? path.resolve(process.env.ROUTECODEX_V3_SOURCE_ROOT)
    : path.resolve(installedV3Root, '..');
  return {
    root: root ? path.resolve(root) : defaultRoot,
    minPureFiles,
    minReusedSteps,
    minL0Chips,
  };
}

const isMain =
  process.argv[1]
  && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  const opts = parseCliArgs(process.argv.slice(2));
  const netlist = buildChipNetlist(opts.root, opts);
  const allErrors = [
    ...netlist.topology_errors,
    ...netlist.registry_errors,
    ...netlist.reuse_errors,
    ...netlist.zero_branch_errors,
    ...netlist.ratchet_errors,
  ];
  if (allErrors.length > 0) {
    console.error('[verify:v3-chip-netlist] failed');
    for (const err of allErrors) {
      console.error(`- [${err.kind}] ${err.detail}`);
    }
    process.exit(1);
  }
  const s = netlist.summary;
  console.log('[verify:v3-chip-netlist] ok');
  console.log(
    `- circuits: ${s.circuits} | chips: ${s.chips} | registered: ${s.registered_chips} (L0: ${s.l0_chips})`,
  );
  console.log(
    `- circuit_pure_files: ${s.circuit_pure_files} | reused_step_fns: ${s.reused_step_fns} | single_chip_circuits: ${s.single_chip_circuits}`,
  );
  console.log(
    `- topology_errors: ${s.topology_errors} | registry_errors: ${s.registry_errors} | reuse_errors: ${s.reuse_errors} | zero_branch_errors: ${s.zero_branch_errors}`,
  );
}
