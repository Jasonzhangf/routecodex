#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import YAML from 'yaml';

const v3Root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const root = process.env.ROUTECODEX_V3_SOURCE_ROOT
  ? path.resolve(process.env.ROUTECODEX_V3_SOURCE_ROOT)
  : path.resolve(v3Root, '..');

const requiredGraphs = [
  'docs/architecture/dagpipe/v3.operation_runner.request.graph.json',
  'docs/architecture/dagpipe/v3.operation_runner.response.graph.json',
  'docs/architecture/dagpipe/v3.operation_runner.error.graph.json',
];
const missingRequiredGraphs = requiredGraphs.filter((rel) => !fs.existsSync(path.join(root, rel)));
if (missingRequiredGraphs.length > 0) {
  for (const rel of missingRequiredGraphs) console.error(`missing required operation graph ${rel}`);
  process.exit(1);
}
function forEachGraph(callback) {
  for (const rel of requiredGraphs) callback(rel);
}
const fieldProfilesRel = 'docs/architecture/manifests/v3.operation_runner.field_profiles.v1.yml';
const fieldProfiles = loadYaml(fieldProfilesRel);
const failures = [];

const errorDecisionRel = 'v3/crates/routecodex-v3-runtime/src/operation_runner/error_decision.rs';
const errorDecisionSource = fs.readFileSync(path.join(root, errorDecisionRel), 'utf8');
if (!/\brun_precompiled_error_02_to_05\s*\(/u.test(errorDecisionSource)) {
  failures.push(`${errorDecisionRel}: production decisions must execute the compiled Err02–Err05 slice`);
}
if (/\bdefine_graph_callback_operator!\s*\(/u.test(errorDecisionSource)) {
  failures.push(`${errorDecisionRel}: error decisions must use native typed bind_chips chains without callback-operator wrappers`);
}
if (/\bArc\s*<\s*Mutex\s*<\s*Option\b/u.test(errorDecisionSource)) {
  failures.push(`${errorDecisionRel}: error decisions must not use Arc<Mutex<Option<...>>> side-channel slots between chips`);
}
for (const retiredFsmRel of [
  'v3/crates/routecodex-v3-runtime/src/operation_runner/error_pipeline_fsm.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/request_pipeline_fsm.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/response_pipeline_fsm.rs',
]) {
  if (fs.existsSync(path.join(root, retiredFsmRel))) {
    failures.push(`${retiredFsmRel}: out-of-graph duplicate step-sequence FSM must stay physically deleted`);
  }
}
for (const chipRunnerRel of [
  'v3/crates/routecodex-v3-runtime/src/operation_runner/mod.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/provider_request.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/response.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/plan_mode_fsm.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/refill_fsm.rs',
]) {
  const chipRunnerSource = fs.readFileSync(path.join(root, chipRunnerRel), 'utf8');
  if (/\bdefine_graph_callback_operator!\b/u.test(chipRunnerSource)) {
    failures.push(`${chipRunnerRel}: callback-operator wrapper macro must stay physically deleted in favor of native bind_chips chains`);
  }
  if (/\bArc\s*<\s*Mutex\s*<\s*Option\b/u.test(chipRunnerSource)) {
    failures.push(`${chipRunnerRel}: same-process chip runners must not use Arc<Mutex<Option<...>>> side-channel slots`);
  }
}
const fsmLibRel = 'v3/crates/routecodex-v3-fsm/src/lib.rs';
const fsmLibSource = fs.readFileSync(path.join(root, fsmLibRel), 'utf8');
if (/\bstruct\s+TableFsmDriver\b/u.test(fsmLibSource)) {
  failures.push(`${fsmLibRel}: retired stateful out-of-graph TableFsmDriver shell must stay physically deleted`);
}
const requiredOntologyWriteGuards = [
  ['v3/crates/routecodex-v3-provider-responses/src/health/probe_schedule.rs', 'check_cooldown_trial_permit_count'],
  ['v3/crates/routecodex-v3-provider-responses/src/health.rs', 'check_health_cooldown_episode_count'],
  ['v3/crates/routecodex-v3-runtime/src/operation_runner/lifecycle.rs', 'check_request_active_attempt_count'],
  ['v3/crates/routecodex-v3-runtime/src/operation_runner/lifecycle.rs', 'check_attempt_error_settlement_count'],
  ['v3/crates/routecodex-v3-runtime/src/operation_runner/refill_fsm.rs', 'check_request_refill_budget_count'],
  ['v3/crates/routecodex-v3-runtime/src/execution_control.rs', 'check_request_excluded_provider_count'],
];
for (const [guardRel, guardFn] of requiredOntologyWriteGuards) {
  const guardSource = fs.readFileSync(path.join(root, guardRel), 'utf8');
  if (!new RegExp(`\\b${guardFn}\\s*\\(`, 'u').test(guardSource)) {
    failures.push(`${guardRel}: missing production Ontology write-time cardinality guard ${guardFn}`);
  }
}
const serverRouterRel = 'v3/crates/routecodex-v3-server/src/lib.rs';
const serverRouterSource = fs.readFileSync(path.join(root, serverRouterRel), 'utf8');
if (!serverRouterSource.includes('/_routecodex/dagpipe/inspect')) {
  failures.push(`${serverRouterRel}: server listener router must expose loopback /_routecodex/dagpipe/inspect endpoint`);
}
const cliMainRel = 'v3/crates/routecodex-v3-cli/src/main.rs';
const cliMainSource = fs.readFileSync(path.join(root, cliMainRel), 'utf8');
if (!/\bv3_dagpipe_inspect_report\s*\(/u.test(cliMainSource)) {
  failures.push(`${cliMainRel}: rccv3 CLI must expose v3_dagpipe_inspect_report() via public inspect subcommand`);
}
for (const compileChipRel of [
  'v3/crates/routecodex-v3-config/src/ontology.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/error_decision.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/precompiled.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/plan_mode_fsm.rs',
  'v3/crates/routecodex-v3-runtime/src/operation_runner/refill_fsm.rs',
]) {
  const compileChipSource = fs.readFileSync(path.join(root, compileChipRel), 'utf8');
  if (!/#\[(?:appsdk_chip_compiler::)?compile_chips\b/u.test(compileChipSource)) {
    failures.push(`${compileChipRel}: static chip circuits must compile at build time via #[compile_chips]`);
  }
  if (/\bontology::bind_chips\s*\(|(?<!StaticChain::)(?<!SLOT\.)\bbind_chips\s*\(/u.test(compileChipSource)) {
    failures.push(`${compileChipRel}: fixed chip circuits must use StaticChain::bind_chips or FixedChips::bind_chips rather than raw dynamic bind_chips`);
  }
}

// Err01 single-entry gate: production Runtime and Server code must raise Error01 sources
// through the Err01 operator slice (`run_v3_err01_source_raised_operator`, or
// its typed wrappers `raise_v3_source_via_err01` / `direct_plain_error`), never
// by calling the raw `build_v3_error_01_*` constructors directly.
//
// Legal domains (exhaustive, by construction — not a blanket relaxation):
//   1. the Err01 operator implementation itself
//      (`operation_runner/operators/err01_source_raised.rs`);
//   2. `#[cfg(test)]` regions, inline `#[cfg(test)]` items and test files;
//   3. the Runtime operator's own failure-diagnostic leaves below. The exception is
//      pinned per call site (file + enclosing fn + max number of raw
//      constructors), so a new raw call in the same function still fails.
const err01RuntimeSrcRel = 'v3/crates/routecodex-v3-runtime/src';
const err01ServerSrcRel = 'v3/crates/routecodex-v3-server/src';
const err01OperatorImplRel = `${err01RuntimeSrcRel}/operation_runner/operators/err01_source_raised.rs`;
const err01DiagnosticLeafSites = new Map([
  // Reconstruct the origin before running the operator, and build the two
  // typed diagnostic leaves when the operator itself fails. Running Error01 a
  // second time here would erase the original operator fault.
  [`${err01RuntimeSrcRel}/provider_failure_runtime_policy.rs::raise_v3_source_via_err01`, 3],
  [`${err01RuntimeSrcRel}/provider_failure_runtime_policy.rs::relay_error_operator_fault`, 1],
  [`${err01RuntimeSrcRel}/provider_failure_runtime_policy.rs::relay_error_operator_fault_from_err01_source`, 1],
  [`${err01RuntimeSrcRel}/kernel/direct_runtime_helpers.rs::build_v3_direct_source_raised_external`, 2],
  [`${err01RuntimeSrcRel}/kernel/direct_runtime_helpers.rs::direct_policy_failure`, 1],
  [`${err01RuntimeSrcRel}/kernel/direct_runtime_helpers_stream.rs::sdk_fault_leaf_source`, 1],
]);
function listRuntimeRustFiles(relDir) {
  const absolute = path.join(root, relDir);
  const entries = fs.readdirSync(absolute, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const rel = `${relDir}/${entry.name}`;
    if (entry.isDirectory()) files.push(...listRuntimeRustFiles(rel));
    else if (entry.name.endsWith('.rs')) files.push(rel);
  }
  return files;
}
/**
 * Produce a line- and column-preserving Rust code view for Err01 scanning.
 *
 * Comments and quoted literals are masked with spaces; every newline inside a
 * multi-line comment or raw string is preserved, so original line numbers and
 * columns stay valid. Parsing runs left to right, and a literal (including its
 * prefix) is consumed before any slash inside it can start a comment. Rust forms
 * covered here: line comments, nested-capable block comments, normal quoted
 * strings with escapes, with optional `b`/`c` prefixes; raw strings with optional
 * `b`/`c` prefixes and one or more `#` delimiters; and valid character literals
 * with optional `b` prefix, without swallowing lifetimes or labels such as
 * `'static` or `'label:`. Trivia is never deleted and tokens are never joined.
 */
function err01NormalizeRustSource(text) {
  const out = text.split('');
  let index = 0;
  const blank = (from, to) => {
    for (let cursor = from; cursor < to; cursor += 1) {
      out[cursor] = text[cursor] === '\n' || text[cursor] === '\r' ? text[cursor] : ' ';
    }
  };
  const hashCount = (from) => {
    let count = 0;
    while (from + count < text.length && text[from + count] === '#') count += 1;
    return count;
  };
  while (index < text.length) {
    const char = text[index];
    const charAt = (offset) => text[index + offset];
    const isStringPrefix = (offset) => {
      const prefix = charAt(offset);
      if (prefix !== 'b' && prefix !== 'c') return false;
      return charAt(offset + 1) === '"' || (charAt(offset + 1) === 'r' && charAt(offset + 2) === '"')
        || (charAt(offset + 1) === 'r' && charAt(offset + 2) === '#');
    };
    const prefixLength = char === 'b' || char === 'c' ? 1 : 0;
    if ((char === '"' || char === 'r') || isStringPrefix(0)) {
      const literalStart = index;
      let cursor = index + prefixLength;
      let raw = false;
      let hashes = 0;
      if (text[cursor] === 'r') {
        raw = true;
        cursor += 1;
        hashes = hashCount(cursor);
        cursor += hashes;
      }
      if (text[cursor] !== '"') {
        index += 1;
        continue;
      }
      cursor += 1;
      let closed = false;
      while (cursor < text.length) {
        const current = text[cursor];
        if (raw) {
          if (current === '"' && hashCount(cursor + 1) >= hashes) {
            cursor += 1 + hashes;
            closed = true;
            break;
          }
          cursor += 1;
          continue;
        }
        if (current === '\\') {
          cursor += 2;
          continue;
        }
        if (current === '"') {
          cursor += 1;
          closed = true;
          break;
        }
        cursor += 1;
      }
      if (!closed) {
        // An unterminated literal is left untouched so real syntax errors stay
        // visible instead of being masked as trivia.
        index += 1;
        continue;
      }
      blank(literalStart, cursor);
      index = cursor;
      continue;
    }
    if (char === "'") {
      const literal = /^'(?:\\(?:u\{[0-9A-Fa-f_]{1,6}\}|x[0-9A-Fa-f]{2}|n|r|t|0|'|"|\\)|[^'\\])'(?![A-Za-z0-9_])/u
        .exec(text.slice(index, index + 12));
      if (literal) {
        blank(index, index + literal[0].length);
        index += literal[0].length;
        continue;
      }
      index += 1;
      continue;
    }
    if (char === '/' && charAt(1) === '/') {
      const end = text.indexOf('\n', index);
      const stop = end === -1 ? text.length : end;
      blank(index, stop);
      index = stop;
      continue;
    }
    if (char === '/' && charAt(1) === '*') {
      let depth = 1;
      let cursor = index + 2;
      while (cursor < text.length && depth > 0) {
        if (text[cursor] === '/' && text[cursor + 1] === '*') {
          depth += 1;
          cursor += 2;
        } else if (text[cursor] === '*' && text[cursor + 1] === '/') {
          depth -= 1;
          cursor += 2;
        } else {
          cursor += 1;
        }
      }
      blank(index, cursor);
      index = cursor;
      continue;
    }
    index += 1;
  }
  return out.join('');
}
function isErr01TestSource(file) {
  return /(^|\/)tests?\//u.test(file)
    || /(^|\/)tests?\.rs$/u.test(file)
    || /_tests?\.rs$/u.test(file);
}
/**
 * Classify every line once: brace depth, enclosing `fn` (name, opening depth,
 * whether that fn is inline `#[cfg(test)]`), and whether the line sits in a
 * `#[cfg(test)]` mod.
 *
 * Two rules keep this exact:
 *   - a cfg attribute belongs to the item that immediately follows it, so the
 *     pending flag is consumed by the very next item and never carried to a
 *     later one (a `#[cfg(test)] use …` must not mark the next fn as test);
 *   - depth accumulates on every line, so multi-line `use { … }` braces are
 *     counted and mod/fn scope pops stay aligned.
 */
function analyzeErr01Scopes(lines) {
  const depthAt = new Array(lines.length).fill(0);
  const fnAt = new Array(lines.length).fill(null);
  const innerTest = new Array(lines.length).fill(false);
  const inUseItem = new Array(lines.length).fill(false);
  const modStack = [];
  let depth = 0;
  let pendingCfgTest = false;
  let openUseItem = false;
  for (let index = 0; index < lines.length; index += 1) {
    const code = lines[index].text;
    depthAt[index] = depth;
    const modMatch = code.match(/^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)/u);
    const fnMatch = code.match(/^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?fn\s+([A-Za-z0-9_]+)/u);
    const useStart = /^\s*(?:pub(?:\([^)]*\))?\s+)?use\b/u.test(code);
    if (openUseItem) {
      // Continuation lines of a multi-line `use` item: the pending cfg flag was
      // already consumed by the item head, so nothing to do here.
      inUseItem[index] = true;
      if (/;\s*$/u.test(code)) openUseItem = false;
    } else if (useStart) {
      openUseItem = !/;\s*$/u.test(code);
      inUseItem[index] = true;
      pendingCfgTest = false;
    } else if (/^\s*#\s*\[/u.test(code)) {
      if (/^\s*#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*$/u.test(code)) pendingCfgTest = true;
    } else if (/^\s*$/u.test(code)) {
      // Blank lines do not break an attribute/item pairing.
    } else if (modMatch) {
      modStack.push({ openDepth: depth, cfgTest: pendingCfgTest });
      pendingCfgTest = false;
    } else if (fnMatch) {
      fnAt[index] = { name: fnMatch[1], openDepth: depth, cfgTest: pendingCfgTest };
      pendingCfgTest = false;
    } else {
      pendingCfgTest = false;
    }
    depth += (code.match(/\{/gu) ?? []).length - (code.match(/\}/gu) ?? []).length;
    while (modStack.length && depth <= modStack[modStack.length - 1].openDepth) modStack.pop();
    innerTest[index] = modStack.some((frame) => frame.cfgTest);
  }
  return { depthAt, fnAt, innerTest, inUseItem };
}
function err01EnclosingFn(scopes, index) {
  for (let cursor = index; cursor >= 0; cursor -= 1) {
    const fn = scopes.fnAt[cursor];
    if (!fn) continue;
    // A hit is inside the fn only while still deeper than the fn's opening depth.
    return scopes.depthAt[index] > fn.openDepth ? fn : null;
  }
  return null;
}
/**
 * Alias imports defeat a text scan of the constructor name, so reject any
 * `use` item that renames a raw `build_v3_error_01_*` symbol, including grouped
 * and multi-line forms.
 */
function err01AliasedImportHits(lines) {
  const hits = [];
  for (let index = 0; index < lines.length; index += 1) {
    const head = lines[index].text;
    if (!/^\s*(?:pub(?:\([^)]*\))?\s+)?use\b/u.test(head)) continue;
    let item = head;
    let end = index;
    while (!/;\s*$/u.test(lines[end].text) && end + 1 < lines.length) {
      end += 1;
      item += ` ${lines[end].text}`;
    }
    if (!/build_v3_error_01_[A-Za-z0-9_]*\s+as\s+[A-Za-z0-9_]+/u.test(item)) continue;
    hits.push({ index, end, line: index + 1 });
    index = end;
  }
  return hits;
}
for (const file of [err01RuntimeSrcRel, err01ServerSrcRel].flatMap(listRuntimeRustFiles)) {
  if (file === err01OperatorImplRel) continue;
  const lines = err01NormalizeRustSource(fs.readFileSync(path.join(root, file), 'utf8'))
    .split('\n')
    .map((text, offset) => ({ text, line: offset + 1, file }));
  const testFile = isErr01TestSource(file);
  if (testFile) continue;
  const scopes = analyzeErr01Scopes(lines);
  const siteCounts = new Map();
  lines.forEach((line, index) => {
    if (!line.text.includes('build_v3_error_01_')) return;
    if (scopes.innerTest[index]) return;
    if (scopes.inUseItem[index]) return;
    // Count every raw constructor on the line, not just the line once: a second
    // raw call added beside an allowlisted one must still exceed the quota.
    const rawCalls = (line.text.match(/\bbuild_v3_error_01_/gu) ?? []).length;
    if (rawCalls === 0) return;
    const fn = err01EnclosingFn(scopes, index);
    if (fn?.cfgTest) return;
    if (fn) {
      siteCounts.set(`${file}::${fn.name}`, (siteCounts.get(`${file}::${fn.name}`) ?? 0) + rawCalls);
    }
    const limit = fn && file.startsWith(`${err01RuntimeSrcRel}/`)
      ? err01DiagnosticLeafSites.get(`${file}::${fn.name}`)
      : undefined;
    if (limit && (siteCounts.get(`${file}::${fn.name}`) ?? 0) <= limit) return;
    failures.push(
      `${file}:${line.line}: production code must raise Error01 through the Err01 operator`
      + ' (`run_v3_err01_source_raised_operator` / `raise_v3_source_via_err01`),'
      + ` not the raw \`build_v3_error_01_*\` constructor (enclosing fn: ${fn?.name ?? '<module level>'})`,
    );
  });
  for (const hit of err01AliasedImportHits(lines)) {
    if (scopes.innerTest[hit.index]) continue;
    failures.push(
      `${file}:${hit.line}: production code must not import a raw \`build_v3_error_01_*\` constructor`
      + ' under an alias; call the Err01 operator slice instead',
    );
  }
}

function loadYaml(rel) {
  return YAML.parse(fs.readFileSync(path.join(root, rel), 'utf8')) ?? {};
}

function parseTmpGraph(parsed) {
  return parsed;
}

function normalizeArc(contract) {
  return {
    id: contract?.id ?? '',
    schema_ref: contract?.schema_ref ?? '',
    schema: contract?.schema ?? '',
  };
}

const sdkValueTypes = new Set(['Any', 'Null', 'Boolean', 'Number', 'String', 'Array', 'ArrayOf', 'Object']);

function stripEnum(value) {
  return String(value ?? '').replace(/^enum\(|\)$/gu, '').split(',').map((v) => v.trim()).filter(Boolean);
}

function normalizedPath(value) {
  return String(value ?? '').replace(/\[\]/gu, '[]');
}

function ancestorPath(value) {
  return normalizedPath(value).replace(/\[\]/gu, '.');
}

function collectTypedOperatorProfiles(fieldProfiles, failures) {
  const profiles = fieldProfiles?.binding_contract?.typed_operator_profiles ?? {};
  const result = new Map();
  for (const [operatorKey, directions] of Object.entries(profiles)) {
    if (!operatorKey.includes('@')) {
      failures.push(`binding_contract typed_operator_profiles key ${operatorKey} must be operator@version`);
      continue;
    }
    for (const [direction, params] of Object.entries(directions ?? {})) {
      if (!['client_request_to_chat', 'chat_to_provider', 'provider_response_to_chat', 'chat_to_client_response'].includes(direction)) {
        failures.push(`binding_contract typed_operator_profiles ${operatorKey} has unknown direction ${direction}`);
      }
      if (params?.direction || params?.direction_bindings) {
        failures.push(`binding_contract typed_operator_profiles ${operatorKey}:${direction} has direction as an operator param; direction is a binding axis only`);
      }
      const key = `${operatorKey}:${direction}`;
      result.set(key, params ?? {});
    }
  }
  const tableResourceOperators = new Set([
    'routecodex.v3.field.role_value_map@1',
    'routecodex.v3.field.usage_value_map@1',
    'routecodex.v3.field.tool_choice_value_map@1',
    'routecodex.v3.field.finish_reason_value_map@1',
    'routecodex.v3.field.part_type_value_map@1',
    'routecodex.v3.field.request_field_whitelist@1',
    'routecodex.v3.field.parallel_tool_calls_value_map@1',
  ]);
  for (const [key, params] of result) {
    const [operatorKey] = key.split(':');
    if (tableResourceOperators.has(operatorKey) && !params?.table) {
      failures.push(`binding_contract typed_operator_profiles ${key} must declare a table runtime resource`);
    }
  }
  return result;
}

function profileParamsFor(profiles, operatorKey, direction) {
  return profiles.get(`${operatorKey}:${direction}`);
}

function checkTypedParams(profile, params, failures, label) {
  if (!profile) return;
  const allowed = new Set(Object.keys(profile));
  for (const [name, expected] of Object.entries(profile)) {
    const value = params?.[name];
    if (expected === 'resource' || String(expected).startsWith('resource(')) {
      continue;
    }
    if (value === undefined || value === null || value === '') {
      failures.push(`${label} missing typed param ${name}`);
      continue;
    }
    if (typeof value === 'number') continue;
    if (typeof value !== 'string') {
      failures.push(`${label} param ${name} is not typed (${typeof value}: ${value})`);
      continue;
    }
    if (!expected) continue;
    if (expected === 'string' || expected === 'typed' || expected === 'set' || expected === 'resource') {
      if (!value.trim()) failures.push(`${label} param ${name} must be non-empty`);
      continue;
    }
    if (/^enum\(/u.test(expected)) {
      const allowed = stripEnum(expected);
      const actual = stripEnum(value);
      if (allowed.length && !actual.some((item) => allowed.includes(item))) {
        failures.push(`${label} param ${name} value ${value} not allowed by profile ${expected}`);
      }
      continue;
    }
  }
  for (const [name] of Object.entries(params ?? {})) {
    if (['source', 'destination', 'operator'].includes(name)) continue;
    if (!allowed.has(name)) {
      failures.push(`${label} has unexpected param ${name} not allowed by profile`);
    }
  }
}

function collectFieldOperators(fieldProfiles, failures) {
  const nodes = fieldProfiles?.operator_registry?.field_operators
    ?? fieldProfiles?.field_operator_library?.nodes
    ?? [];
  const byKey = new Map();
  for (const entry of nodes) {
    const key = `${entry?.operator}@${entry?.operator_version ?? ''}`;
    if (!entry?.operator || !entry?.operator_version) {
      failures.push('field_operator_library entry missing operator@operator_version');
      continue;
    }
    if (byKey.has(key)) failures.push(`field_operator_library duplicate entry ${key}`);
    for (const [param, value] of Object.entries(entry?.params ?? {})) {
      if (typeof value === 'number') continue;
      if (typeof value !== 'string') {
        failures.push(`field_operator_library ${key} parameter ${param} is not typed (${typeof value})`);
      }
    }
    if (entry?.params && Object.keys(entry.params).length > 0) {
      failures.push(`operator_registry.field_operators ${key} must not carry params; typed_operator_profiles is the unique field-operator schema truth`);
    }
    byKey.set(key, entry);
  }
  return byKey;
}

function loadArcSchemaRegistry(fieldProfiles, failures) {
  const registry = new Map();
  for (const entry of fieldProfiles?.arc_schema_registry?.schemas ?? []) {
    const id = entry?.id;
    const schema = entry?.schema;
    if (!id || !schema) {
      failures.push(`arc_schema_registry entry missing id or schema`);
      continue;
    }
    if (registry.has(id)) failures.push(`duplicate arc_schema_registry entry ${id}`);
    if (!sdkValueTypes.has(schema)) {
      failures.push(`arc_schema_registry ${id} schema ${schema} is not a DAGpipe SDK ValueType`);
    }
    registry.set(id, schema);
  }
  return registry;
}

const requestGraphRel = 'docs/architecture/dagpipe/v3.operation_runner.request.graph.json';
forEachGraph((rel) => {
  const full = path.join(root, rel);
  const parsed = JSON.parse(fs.readFileSync(full, 'utf8'));
  const registry = loadArcSchemaRegistry(fieldProfiles, failures);
  const rawJsonArcRefs = new Map([
    ['source-request', 'v3.operation_runner.arc.source_request'],
    ['client-json', 'v3.operation_runner.arc.client_json'],
  ]);
  const rawJsonArc = (arc) => rel === requestGraphRel
    && rawJsonArcRefs.get(arc?.id) === arc?.schema_ref;
  for (const input of parsed.inputs ?? []) {
    if (!registry.has(input?.schema_ref ?? '')) {
      failures.push(`${rel}: input ARC ${input?.id ?? ''} schema_ref ${input?.schema_ref ?? ''} not in project arc_schema_registry`);
    } else if (registry.get(input.schema_ref) !== input.schema) {
      failures.push(`${rel}: input ARC ${input.id} inline schema does not match arc_schema_registry`);
    }
  }
  for (const node of parsed.nodes ?? []) {
    if (!registry.has(node?.output?.schema_ref ?? '')) {
      failures.push(`${rel}: node ${node?.id ?? ''} output ARC schema_ref ${node?.output?.schema_ref ?? ''} not in project arc_schema_registry`);
    } else if (registry.get(node.output.schema_ref) !== node.output.schema) {
      failures.push(`${rel}: node ${node.id} output ARC inline schema does not match arc_schema_registry`);
    }
  }
  for (const node of parsed.nodes ?? []) {
    if (!node.operator || !node.operator_version) {
      failures.push(`${rel}: node ${node.id} missing operator or operator_version`);
    }
    if (!node.output?.schema_ref) {
      failures.push(`${rel}: node ${node.id} output ARC ${node.output?.id ?? ''} missing schema_ref`);
    }
    if (!node.output?.schema || (node.output.schema === 'Any' && !rawJsonArc(node.output))) {
      failures.push(`${rel}: node ${node.id} output ARC ${node.output?.id ?? ''} uses generic Any schema`);
    }
  }
  for (const input of parsed.inputs ?? []) {
    if (!input.schema_ref) failures.push(`${rel}: input ARC ${input.id} missing schema_ref`);
    if (!input.schema || (input.schema === 'Any' && !rawJsonArc(input))) failures.push(`${rel}: input ARC ${input.id} uses generic Any schema`);
  }
  const r = spawnSync('dagpipe', ['graph', 'validate', rel], {
    cwd: root,
    encoding: 'utf8',
  });
  if (r.status !== 0) {
    failures.push(`${rel}: dagpipe graph validate failed\n${r.stdout}\n${r.stderr}`);
  }
});

const resourceMap = YAML.parse(fs.readFileSync(path.join(root, 'docs/architecture/v3-resource-operation-map.yml'), 'utf8'));
const mainlineMap = YAML.parse(fs.readFileSync(path.join(root, 'docs/architecture/v3-mainline-call-map.yml'), 'utf8'));
const verificationMap = YAML.parse(fs.readFileSync(path.join(root, 'docs/architecture/v3-verification-map.yml'), 'utf8'));
const semanticMatrix = loadYaml('docs/architecture/reviews/v3-protocol-semantic-field-matrix.yml');

function buildSourcePathIndex() {
  const byProtocol = new Map();
  const byNormalized = new Map();
  for (const protocol of Object.keys(semanticMatrix?.source_inventory ?? {})) {
    const exact = new Set();
    const normalized = new Set();
    const normProtocol = protocol === 'openai_chat_extension' ? 'openai_chat' : protocol;
    for (const rows of Object.values(semanticMatrix.source_inventory[protocol] ?? {})) {
      if (!Array.isArray(rows)) continue;
      for (const sourcePath of rows) {
        if (!String(sourcePath ?? '').trim()) continue;
        exact.add(`${protocol}:${sourcePath}`);
        normalized.add(`${normProtocol}:${normalizedPath(sourcePath)}`);
      }
    }
    byProtocol.set(protocol, { exact, normalized });
    for (const value of normalized) {
      byNormalized.set(value, protocol);
    }
  }
  return { byProtocol, byNormalized };
}
const sourcePathIndex = buildSourcePathIndex();

function sourcePathExists(protocol, sourcePath) {
  const info = sourcePathIndex.byProtocol.get(protocol);
  if (info?.exact.has(`${protocol}:${sourcePath}`)) return true;
  return sourcePathIndex.byNormalized.has(`${normalizedProtocol(protocol)}:${normalizedPath(sourcePath)}`);
}

if (fieldProfiles.contract_id !== 'v3.operation_runner.field_profiles') {
  failures.push(`${fieldProfilesRel}: contract_id must be v3.operation_runner.field_profiles`);
}
if (fieldProfiles.business_unmatched_value?.operator !== 'routecodex.v3.field.lossless_preserve@1'
  || fieldProfiles.business_unmatched_value?.value_owner !== 'chat_extension_opaque_record'
  || fieldProfiles.business_unmatched_value?.inverse_reference_owner !== 'typed_request_inverse_context_or_response_provenance'
  || fieldProfiles.business_unmatched_value?.preserve !== 'original_path_value_encoding_and_inverse_association'
  || fieldProfiles.business_unmatched_value?.admission !== 'continue_request_or_response'
  || fieldProfiles.business_unmatched_value?.projection !== 'return_to_same_client_protocol_without_semantic_rewrite') {
  failures.push(`${fieldProfilesRel}: unmatched business values must preserve the original value and inverse association without local rejection`);
}
for (const [key, referenceOwner] of [
  ['unrepresentable_request', 'request inverse context'],
  ['unrepresentable_response', 'response provenance'],
]) {
  const contract = String(fieldProfiles.field_walker?.error_contract?.[key] ?? '');
  if (!contract.includes('chat_extension_opaque_record') || !contract.includes(referenceOwner)
    || !contract.includes('typed reference')) {
    failures.push(`${fieldProfilesRel}: ${key} must keep business value in the Chat extension and only a typed reference in ${referenceOwner}`);
  }
}
if (!String(fieldProfiles.runtime_failure_class_rule ?? '').includes('cannot trigger that class by itself')) {
  failures.push(`${fieldProfilesRel}: business shape mismatch must not trigger local failure_class`);
}
for (const oldPolicy of ['reject_ambiguous_multi_system_without_inverse', 'reject_conflicting_max_output_tokens', 'explicit_fail_if_target_cannot_represent']) {
  if (JSON.stringify(fieldProfiles).includes(oldPolicy)) failures.push(`${fieldProfilesRel}: obsolete local business rejection policy ${oldPolicy}`);
}

const operatorRegistry = new Map();
const fieldOperatorLibrary = collectFieldOperators(fieldProfiles, failures);
const typedOperatorProfiles = collectTypedOperatorProfiles(fieldProfiles, failures);
const arcSchemaRegistry = loadArcSchemaRegistry(fieldProfiles, failures);
const allowedParamTypes = new Set(['string', 'enum', 'resource', 'typed', 'number', 'set', 'preserve', '598', '599', '502']);
for (const entry of fieldProfiles?.operator_registry?.nodes ?? []) {
  const key = `${entry?.operator}@${entry?.operator_version ?? ''}`;
  if (!entry?.operator || !entry?.operator_version) failures.push(`${fieldProfilesRel}: operator_registry entry missing operator@operator_version`);
  if (operatorRegistry.has(key)) failures.push(`${fieldProfilesRel}: duplicate operator registry entry ${key}`);
  for (const [param, value] of Object.entries(entry?.params ?? {})) {
    if (typeof value === 'number') continue;
    if (typeof value !== 'string' || !allowedParamTypes.has(value)) {
      failures.push(`${fieldProfilesRel}: operator ${key} parameter ${param} is not a typed parameter (${typeof value})`);
    }
  }
  operatorRegistry.set(key, entry);
}

const seenArcRefs = new Set();
forEachGraph((rel) => {
  const parsed = JSON.parse(fs.readFileSync(path.join(root, rel), 'utf8'));
  for (const input of parsed.inputs ?? []) {
    const key = input.schema_ref ?? '';
    if (!key) continue;
    if (seenArcRefs.has(key)) failures.push(`${rel}: duplicate schema_ref ${key}`);
    seenArcRefs.add(key);
  }
  for (const node of parsed.nodes ?? []) {
    const key = node.output?.schema_ref ?? '';
    if (!key) continue;
    if (seenArcRefs.has(key)) failures.push(`${rel}: duplicate schema_ref ${key}`);
    seenArcRefs.add(key);
  }
});

forEachGraph((rel) => {
  const parsed = JSON.parse(fs.readFileSync(path.join(root, rel), 'utf8'));
  for (const node of parsed.nodes ?? []) {
    const opKey = `${node.operator}@${node.operator_version}`;
    if (!operatorRegistry.has(opKey)) {
      failures.push(`${rel}: node ${node.id} operator ${opKey} not in field profile operator_registry`);
    }
  }
});

for (const row of fieldProfiles?.path_consumers ?? []) {
  for (const [direction, operatorKey] of Object.entries(row?.consumers ?? {})) {
    if (!fieldOperatorLibrary.has(operatorKey)) {
      failures.push(`path_consumers ${row?.protocol ?? ''}.${row?.section ?? ''}.${row?.path ?? ''} direction ${direction} uses ${operatorKey} which is not a registered field_operator_library entry`);
    }
  }
}
for (const row of fieldProfiles?.extension_path_consumers ?? []) {
  for (const [direction, operatorKey] of Object.entries(row?.consumers ?? {})) {
    if (!fieldOperatorLibrary.has(operatorKey)) {
      failures.push(`extension_path_consumers path ${row?.path ?? ''} direction ${direction} uses ${operatorKey} which is not a registered field_operator_library entry`);
    }
  }
}

const normalizedProtocol = (protocol) => protocol === 'openai_chat_extension' ? 'openai_chat' : protocol;
const standardBindingKeys = new Set();
for (const row of fieldProfiles?.path_consumers ?? []) {
  standardBindingKeys.add(`${normalizedProtocol(row?.protocol)}:${normalizedPath(row?.path)}`);
}
for (const row of fieldProfiles?.extension_path_consumers ?? []) {
  const key = `${normalizedProtocol(row?.protocol)}:${normalizedPath(row?.path)}`;
  if (standardBindingKeys.has(key)) {
    // Standard inventory is the consumption truth. The extension row is an
    // extended-superset provenance alias for the same normalized path and is
    // intentionally excluded from per-direction consumption checks below.
  }
}

const bindingContract = fieldProfiles?.binding_contract;
if (!bindingContract) {
  failures.push(`${fieldProfilesRel}: missing binding_contract`);
} else {
  const directionNames = new Set(['client_request_to_chat', 'chat_to_provider', 'provider_response_to_chat', 'chat_to_client_response']);
  for (const binding of bindingContract?.direction_bindings ?? []) {
    const direction = binding?.direction ?? '';
    if (!directionNames.has(direction)) failures.push(`${fieldProfilesRel}: binding_contract direction_bindings has unknown direction ${direction}`);
    for (const key of ['source', 'destination', 'operator', 'typed_params']) {
      if (!binding?.[key]) failures.push(`${fieldProfilesRel}: binding_contract direction ${direction} missing ${key}`);
    }
    const operatorKey = binding?.operator;
    if (operatorKey && !fieldOperatorLibrary.has(operatorKey)) {
      failures.push(`${fieldProfilesRel}: binding_contract direction ${direction} operator ${operatorKey} is not a registered field_operator_library entry`);
    }
    const params = binding?.typed_params ?? {};
  }
}

for (const [inventory, rows] of [
  ['path_consumers', fieldProfiles?.path_consumers ?? []],
  ['extension_path_consumers', fieldProfiles?.extension_path_consumers ?? []],
]) {
  for (const row of rows) {
    const label = `${inventory} ${row?.protocol ?? ''}:${row?.section ?? ''}:${row?.path ?? ''}`;
    if (row?.structure_only === true && row?.parent_owned !== true) {
      failures.push(`${fieldProfilesRel}: ${label} structure_only row must set parent_owned true`);
    }
    if (row?.parent_owned === true && row?.structure_only === true && Object.keys(row?.consumers ?? {}).length === 0) continue;
    for (const [direction, operatorKey] of Object.entries(row?.consumers ?? {})) {
      const params = row?.params ?? {};
      if (Object.prototype.hasOwnProperty.call(params, 'direction')) {
        failures.push(`${fieldProfilesRel}: ${label} uses static params.direction instead of runner-injected direction; remove it from row params`);
      }
      const hasDirectionOverride = Object.prototype.hasOwnProperty.call(params, 'direction')
        || Object.prototype.hasOwnProperty.call(params, 'direction_bindings');
      const profile = profileParamsFor(typedOperatorProfiles, operatorKey, direction);
      if (!profile) {
        failures.push(`${fieldProfilesRel}: ${label} direction ${direction} operator ${operatorKey} has no typed_operator_profile`);
        continue;
      }
      if (row?.structure_only === true && Object.keys(row?.consumers ?? {}).length > 0) {
        failures.push(`${fieldProfilesRel}: ${label} structure_only row must not declare consumers`);
      }
      const bindings = row?.params?.direction_bindings;
      if (bindings) {
        for (const [bindingDirection, binding] of Object.entries(bindings)) {
          const key = `${label} direction_binding ${bindingDirection}`;
          for (const required of ['source', 'destination', 'operator']) {
            if (!binding?.[required]) failures.push(`${fieldProfilesRel}: ${key} missing ${required}`);
          }
          if (binding?.operator !== row?.consumers?.[bindingDirection]) {
            failures.push(`${fieldProfilesRel}: ${key} operator ${binding?.operator ?? ''} must match consumers.${bindingDirection} ${row?.consumers?.[bindingDirection] ?? ''}`);
          }
          checkTypedParams(profile, binding, failures, `${fieldProfilesRel}: ${key}`);
        }
        if (!bindings[direction]) {
          failures.push(`${fieldProfilesRel}: ${label} direction ${direction} missing direction_binding for operator ${operatorKey}`);
        }
      } else {
        checkTypedParams(profile, params, failures, `${fieldProfilesRel}: ${label} direction ${direction} operator ${operatorKey}`);
      }
    }
  }
}

const allRows = [
  ...(fieldProfiles?.path_consumers ?? []).map((row) => ({ ...row, inventory: 'path_consumers' })),
  ...(fieldProfiles?.extension_path_consumers ?? []).map((row) => ({ ...row, inventory: 'extension_path_consumers' })),
];
for (const direction of ['client_request_to_chat', 'chat_to_provider', 'provider_response_to_chat', 'chat_to_client_response']) {
  const rows = allRows.filter((row) => row?.consumers?.[direction] && row?.structure_only !== true);
  for (const row of rows) {
    const key = `${normalizedProtocol(row.protocol)}:${normalizedPath(row.path)}`;
    if (standardBindingKeys.has(key) && row.inventory === 'extension_path_consumers') continue;
    const parent = rows.find((candidate) => {
      if (candidate === row) return false;
      if (normalizedProtocol(candidate.protocol) !== normalizedProtocol(row.protocol)) return false;
      if (candidate.structure_only === true) return false;
      return ancestorPath(row.path).startsWith(`${ancestorPath(candidate.path)}.`);
    });
    if (parent) {
      failures.push(`${fieldProfilesRel}: parent-child overlap direction ${direction} parent ${parent.path} and child ${row.path}; parent must be structure_only or must not have descendant consumers`);
    }
  }
}

const toolPayloadPaths = new Set();
for (const entry of fieldProfiles?.field_walker?.opaque_tool_payload_paths ?? []) {
  if (!entry?.protocol || !entry?.section || !entry?.path) {
    failures.push(`${fieldProfilesRel}: field_walker.opaque_tool_payload_paths entry missing protocol/section/path`);
    continue;
  }
  toolPayloadPaths.add(`${entry.protocol}:${entry.section}:${entry.path}`);
}
for (const row of allRows) {
  const key = `${row?.protocol}:${row?.section}:${row?.path}`;
  const usesOpaque = ['client_request_to_chat', 'chat_to_provider', 'provider_response_to_chat', 'chat_to_client_response'].some(
    (direction) => row?.consumers?.[direction] === 'routecodex.v3.field.opaque_tool_payload@1',
  );
  if (usesOpaque && !toolPayloadPaths.has(key)) {
    failures.push(`${fieldProfilesRel}: ${key} uses opaque_tool_payload@1 but is not classified in field_walker.opaque_tool_payload_paths`);
  }
  if (row?.structure_only === true) continue;
  if (!toolPayloadPaths.has(key)) continue;
  for (const direction of ['client_request_to_chat', 'chat_to_provider', 'provider_response_to_chat', 'chat_to_client_response']) {
    const operatorKey = row?.consumers?.[direction];
    if (!operatorKey) continue;
    if (operatorKey !== 'routecodex.v3.field.opaque_tool_payload@1') {
      failures.push(`${fieldProfilesRel}: opaque tool path ${row.protocol}:${row.path} direction ${direction} must use routecodex.v3.field.opaque_tool_payload@1, got ${operatorKey}`);
    }
  }
}
for (const key of toolPayloadPaths) {
  if (!allRows.some((row) => `${row?.protocol}:${row?.section}:${row?.path}` === key)) {
    failures.push(`${fieldProfilesRel}: classified opaque_tool_payload_paths ${key} has no path_consumer binding`);
  }
}

for (const ref of seenArcRefs) {
  if (!arcSchemaRegistry.has(ref)) {
    failures.push(`${fieldProfilesRel}: graph schema_ref ${ref} has no arc_schema_registry entry`);
  }
}

const requestDirections = new Set(['client_request_to_chat', 'chat_to_provider']);
const responseDirections = new Set(['provider_response_to_chat', 'chat_to_client_response']);
function requiredDirections(section) {
  return section === 'response_fields' || section === 'output_fields'
    ? responseDirections
    : requestDirections;
}

const allShapeRows = [];
for (const row of fieldProfiles?.path_consumers ?? []) {
  allShapeRows.push({ ...row, inventory: 'path_consumers' });
}
for (const row of fieldProfiles?.extension_path_consumers ?? []) {
  allShapeRows.push({ ...row, inventory: 'extension_path_consumers' });
}
const shapeToken = (paramsValue) => String(paramsValue ?? '')
  .replace(/^enum\(|\)$/gu, '')
  .split(',')
  .map((item) => item.trim())
  .filter(Boolean);
const structureOnlyContainers = new Set(['object', 'array', 'array_item']);
function validateShapeChildren(row, required) {
  const key = `${row.protocol}:${row.section}:${row.path}`;
  const parentKind = row.union_shape === true ? 'union parent' : 'shape parent';
  const children = Array.isArray(row.shape_children) ? row.shape_children : [];
  if (row.union_shape === true && !children.length) {
    failures.push(`${fieldProfilesRel}: union parent ${key} must declare shape_children`);
  }
  for (const childPath of children) {
    const childKey = `${row.protocol}:${row.section}:${childPath}`;
    if (!sourcePathExists(row.protocol, childPath)) {
      failures.push(`${fieldProfilesRel}: ${parentKind} ${key} shape_children references unknown source inventory path ${childPath}`);
    }
    const child = allRows.find(
      (candidate) => candidate?.protocol === row.protocol && candidate?.path === childPath,
    );
    if (!child) {
      failures.push(`${fieldProfilesRel}: ${parentKind} ${key} missing shape_children row ${childKey}`);
      continue;
    }
    if (row.union_shape === true && !child.structure_only && child.parent_owned === true) {
      failures.push(`${fieldProfilesRel}: union child ${childKey} must set parent_owned false`);
    }
    if (!ancestorPath(childPath).startsWith(`${ancestorPath(row.path)}.`)) {
      failures.push(`${fieldProfilesRel}: ${parentKind} child ${childKey} must be under parent ${row.path}`);
    }
    if (child.structure_only) continue;
    for (const direction of required) {
      if (!child.consumers?.[direction]) {
        failures.push(`${fieldProfilesRel}: ${parentKind} child ${childKey} missing consumer direction ${direction}`);
      }
    }
  }
}

for (const row of allShapeRows) {
  const key = `${row?.protocol ?? ''}:${row?.section ?? ''}:${row?.path ?? ''}`;
  if (row?.structure_only !== true) continue;
  const params = row?.params ?? {};
  const shapes = shapeToken(params.shape);
  if (!shapes.length) continue;
  const required = row.direction === 'response'
    ? responseDirections
    : row.direction === 'request'
      ? requestDirections
      : requiredDirections(row.section);
  if (row?.union_shape === true) {
    if (!shapes.includes('leaf') || !shapes.some((shape) => structureOnlyContainers.has(shape))) {
      failures.push(`${fieldProfilesRel}: union parent ${key} params.shape must include leaf and an object/array container shape`);
    }
    for (const direction of required) {
      if (!row.scalar_consumer?.[direction]) {
        failures.push(`${fieldProfilesRel}: union parent ${key} missing scalar_consumer direction ${direction}`);
      } else if (!fieldOperatorLibrary.has(row.scalar_consumer[direction])) {
        failures.push(`${fieldProfilesRel}: union parent ${key} scalar_consumer ${row.scalar_consumer[direction]} is not a registered field_operator_library entry`);
      }
    }
  } else {
    const hasNonContainer = shapes.some((shape) => !structureOnlyContainers.has(shape));
    if (hasNonContainer) {
      failures.push(`${fieldProfilesRel}: structure_only row ${key} params.shape ${params.shape} must be object/array/array_item`);
    }
  }
  if (row.union_shape === true || Array.isArray(row.shape_children)) {
    validateShapeChildren(row, required);
  }
}

for (const row of allShapeRows) {
  if (row?.structure_only !== true || row?.union_shape !== true) continue;
  const key = `${row.protocol || ''}:${row.section || ''}:${row.path || ''}`;
  const shapes = shapeToken(row.params?.shape);
  const children = new Set(Array.isArray(row.shape_children) ? row.shape_children : []);
  const parentAncestor = ancestorPath(row.path);
  for (const rows of Object.values(semanticMatrix?.source_inventory?.[row.protocol] ?? {})) {
    if (!Array.isArray(rows)) continue;
    for (const sourcePath of rows) {
      if (!String(sourcePath ?? '').trim()) continue;
      if (sourcePath === row.path) continue;
      if (!ancestorPath(sourcePath).startsWith(`${parentAncestor}.`)) continue;
      if (children.has(sourcePath)) continue;
      const objectSegmentChild = !sourcePath.includes('[]') && shapes.includes('object');
      failures.push(
        `${fieldProfilesRel}: union parent ${key} missing required ${objectSegmentChild ? 'object shape' : 'shape'} child ${sourcePath}`,
      );
    }
  }
}

const requiredResponseItemDiscriminatorPaths = new Set([
  'request.input[].id',
  'request.input[].role',
  'request.input[].content',
  'request.input[].status',
  'request.input[].phase',
  'request.input[].text',
  'request.input[].arguments',
  'request.input[].call_id',
  'request.input[].name',
  'request.input[].output',
  'request.input[].input',
  'response.output[].id',
  'response.output[].role',
  'response.output[].content',
  'response.output[].phase',
  'response.output[].status',
  'response.output[].text',
  'response.output[].arguments',
  'response.output[].call_id',
  'response.output[].name',
  'response.output[].output',
  'response.output[].input',
]);
for (const row of allShapeRows) {
  if (row?.protocol !== 'responses') continue;
  if (row.section === 'input_fields' && requiredResponseItemDiscriminatorPaths.has(row.path)) {
    if (!row.typed_discriminator_cases) {
      failures.push(`${fieldProfilesRel}: responses:${row.section}:${row.path} must declare typed_discriminator_cases with discriminator_path request.input[].type`);
    }
  }
  if (row.section === 'output_fields' && requiredResponseItemDiscriminatorPaths.has(row.path)) {
    if (!row.typed_discriminator_cases) {
      failures.push(`${fieldProfilesRel}: responses:${row.section}:${row.path} must declare typed_discriminator_cases with discriminator_path response.output[].type`);
    }
  }
  const contentPartDiscriminator = row.section === 'input_fields'
    && row.path.startsWith('request.input[].content[].')
    ? 'request.input[].content[].type'
    : row.section === 'output_fields'
      && row.path.startsWith('response.output[].content[].')
      ? 'response.output[].content[].type'
      : undefined;
  if (contentPartDiscriminator && row.path !== contentPartDiscriminator) {
    if (!row.typed_discriminator_cases) {
      failures.push(`${fieldProfilesRel}: responses:${row.section}:${row.path} must declare typed_discriminator_cases with discriminator_path ${contentPartDiscriminator}`);
    } else if (row.typed_discriminator_cases.discriminator_path !== contentPartDiscriminator) {
      failures.push(`${fieldProfilesRel}: responses:${row.section}:${row.path} content-part path ${row.path} must use discriminator_path ${contentPartDiscriminator}`);
    }
  }
  validateTypedDiscriminator(row);
}

function validateTypedDiscriminator(row) {
  const d = row?.typed_discriminator_cases;
  if (!d) return;
  const key = `${row.protocol || ''}:${row.section || ''}:${row.path || ''}`;
  if (!d.discriminator_path) {
    failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases missing discriminator_path`);
    return;
  }
  if (!sourcePathExists(row.protocol, d.discriminator_path)) {
    failures.push(`${fieldProfilesRel}: ${key} discriminator_path ${d.discriminator_path} is not in source inventory`);
  }
  if (!Array.isArray(d.cases) || d.cases.length === 0) {
    failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases must declare non-empty cases`);
    return;
  }
  const seen = new Set();
  const seenBranches = new Set();
  for (const branch of d.cases) {
    if (!branch?.type_value || !branch?.semantic_id || !branch?.operator) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases branch missing type_value/semantic_id/operator`);
      continue;
    }
    if (seen.has(branch.type_value) && JSON.stringify(branch.predicates ?? []) === JSON.stringify(d.cases.find((item) => item?.type_value === branch.type_value)?.predicates ?? [])) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases duplicate type_value without distinct predicates ${branch.type_value}`);
    }
    seen.add(branch.type_value);
    const branchKey = JSON.stringify({
      type_value: branch.type_value,
      semantic_id: branch.semantic_id,
      operator: branch.operator,
      predicates: branch.predicates ?? [],
    });
    if (seenBranches.has(branchKey)) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases duplicate branch ${branch.type_value}`);
    }
    seenBranches.add(branchKey);
    if (!fieldOperatorLibrary.has(branch.operator)) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases operator ${branch.operator} is not a registered field_operator_library entry`);
    }
    for (const [direction, operatorKey] of Object.entries(row.consumers ?? {})) {
      if (operatorKey && branch.operator !== operatorKey) {
        failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases operator ${branch.operator} must match consumers.${direction} ${operatorKey}`);
      }
    }
    validateTypedDiscriminatorPredicates(row, key, d, branch);
  }
  validateTypedDiscriminatorRequiredPredicates(row, key, d);
}

function validateTypedDiscriminatorPredicates(row, key, d, branch) {
  const predicates = branch?.predicates;
  if (predicates === undefined) return;
  if (!Array.isArray(predicates) || predicates.length === 0) {
    failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases branch ${branch.type_value} must declare non-empty predicates`);
    return;
  }
  const pathIndex = new Map();
  for (const predicate of predicates) {
    if (!predicate || typeof predicate !== 'object') {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases predicate must be an object`);
      continue;
    }
    if (!predicate.path) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases predicate missing path`);
      continue;
    }
    if (!sourcePathExists(row.protocol, predicate.path)) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases predicate path ${predicate.path} is not in source inventory`);
    }
    const hasState = Object.prototype.hasOwnProperty.call(predicate, 'state');
    const hasValue = Object.prototype.hasOwnProperty.call(predicate, 'value');
    if (!hasValue && !hasState) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases predicate path ${predicate.path} must declare exactly one of value, state: missing, or state: present`);
      continue;
    }
    if (hasValue) {
      if (typeof predicate.value !== 'string' || predicate.value.trim() === '') {
        failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases predicate path ${predicate.path} value must be a non-empty string`);
      }
      if (hasState) {
        failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases predicate path ${predicate.path} must not mix value with state`);
      }
    } else {
      if (predicate.state !== 'missing' && predicate.state !== 'present') {
        failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases predicate path ${predicate.path} state must be missing or present`);
      }
    }
    if (pathIndex.has(predicate.path)) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases branch ${branch.type_value} duplicates predicate path ${predicate.path}`);
    }
    pathIndex.set(predicate.path, predicate);
  }
}

function hasPredicate(predicates, expectedPath, expectedState, expectedValue) {
  return predicates?.some((predicate) => {
    if (predicate?.path !== expectedPath) return false;
    if (expectedState !== undefined && predicate?.state !== expectedState) return false;
    if (expectedValue !== undefined && predicate?.value !== expectedValue) return false;
    return true;
  });
}

function validateTypedDiscriminatorRequiredPredicates(row, key, d) {
  if (row.protocol === 'responses' && row.section === 'input_fields' && row.path === 'request.input[].role') {
    if (!d.cases.some((branch) => branch?.type_value === 'message' && hasPredicate(branch.predicates, 'request.input[].type', 'missing'))) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases missing branch predicate request.input[].type state missing`);
    }
  }
  if (row.protocol === 'responses' && row.section === 'input_fields' && row.path === 'request.input[].content[].text') {
    const reasoningBranch = d.cases.find((branch) => branch?.type_value === 'reasoning_text');
    if (!reasoningBranch || !hasPredicate(reasoningBranch.predicates, 'request.input[].type', undefined, 'reasoning')) {
      failures.push(`${fieldProfilesRel}: ${key} typed_discriminator_cases branch reasoning_text must require parent predicate request.input[].type value reasoning`);
    }
  }
}

const nullBehaviorValues = new Set(['preserve_null']);
const requiredNullBehavior = new Map([
  ['responses:request_fields:request.input', 'preserve_null'],
  ['openai_chat:message_fields:request.messages[].content', 'preserve_null'],
  ['anthropic:content_block_fields:request.messages[].content', 'preserve_null'],
]);

for (const row of allShapeRows) {
  if (row?.structure_only !== true || row?.union_shape !== true) continue;
  const key = `${row.protocol || ''}:${row.section || ''}:${row.path || ''}`;
  const params = row.params ?? {};
  if (row.null_behavior !== undefined) {
    const tokens = shapeToken(row.null_behavior);
    if (tokens.length !== 1 || !nullBehaviorValues.has(tokens[0])) {
      failures.push(`${fieldProfilesRel}: union parent ${key} null_behavior ${row.null_behavior} must be enum(preserve_null)`);
    }
  }
  const expectedNull = requiredNullBehavior.get(key);
  if (expectedNull) {
    const tokens = shapeToken(row.null_behavior);
    if (tokens.length !== 1 || tokens[0] !== expectedNull) {
      failures.push(`${fieldProfilesRel}: union parent ${key} must declare null_behavior enum(${expectedNull}) matching codec evidence`);
    }
  }
  const required = row.direction === 'response'
    ? responseDirections
    : row.direction === 'request'
      ? requestDirections
      : requiredDirections(row.section);
  for (const direction of required) {
    const opKey = row.scalar_consumer?.[direction];
    const profile = opKey ? profileParamsFor(typedOperatorProfiles, opKey, direction) : undefined;
    if (profile) {
      const allowed = shapeToken(profile.shape);
      const rowShapes = shapeToken(params.shape);
      if (allowed.length && !rowShapes.every((shape) => allowed.includes(shape))) {
        failures.push(`${fieldProfilesRel}: union parent ${key} scalar_consumer ${opKey} profile shape ${profile.shape} does not accept declared shape ${params.shape}`);
      }
    }
  }
}

for (const row of allShapeRows) {
  if (row?.structure_only !== true || row?.union_shape !== true) continue;
  const key = `${row.protocol || ''}:${row.section || ''}:${row.path || ''}`;
  const children = new Set(Array.isArray(row.shape_children) ? row.shape_children : []);
  for (const candidate of allShapeRows) {
    if (candidate === row) continue;
    if (candidate.protocol !== row.protocol || candidate.section !== row.section) continue;
    if (!ancestorPath(candidate.path).startsWith(`${ancestorPath(row.path)}.`)) continue;
    if (!children.has(candidate.path)) {
      failures.push(`${fieldProfilesRel}: union parent ${key} shape_children missing child row ${candidate.protocol}:${candidate.section}:${candidate.path}`);
    }
  }
}

function expectedAnthropicContentDiscriminator(row) {
  if (row.protocol !== 'anthropic' || row.structure_only === true) return undefined;
  if (row.section === 'content_block_fields' && row.path.startsWith('request.messages[].content[].')) {
    return 'request.messages[].content[].type';
  }
  if (row.section === 'response_fields' && row.path.startsWith('response.content[].')) {
    return 'response.content[].type';
  }
  return undefined;
}

for (const row of allShapeRows) {
  const discriminatorPath = expectedAnthropicContentDiscriminator(row);
  if (!discriminatorPath || row.path === discriminatorPath) continue;
  const key = `${row.protocol || ''}:${row.section || ''}:${row.path || ''}`;
  if (!row.typed_discriminator_cases) {
    failures.push(`${fieldProfilesRel}: anthropic:${row.section}:${row.path} must declare typed_discriminator_cases with discriminator_path ${discriminatorPath}`);
  } else if (row.typed_discriminator_cases.discriminator_path !== discriminatorPath) {
    failures.push(`${fieldProfilesRel}: anthropic:${row.section}:${row.path} must use discriminator_path ${discriminatorPath}`);
  }
}
const anthropicSignature = allShapeRows.find((row) => row.protocol === 'anthropic'
  && row.section === 'response_fields' && row.path === 'response.content[].signature');
const signatureCases = anthropicSignature?.typed_discriminator_cases?.cases ?? [];
if (signatureCases.length !== 1 || signatureCases[0]?.type_value !== 'thinking'
    || !signatureCases[0]?.predicates?.some((predicate) => predicate.path === 'response.content[].type'
      && predicate.value === 'thinking')) {
  failures.push(`${fieldProfilesRel}: Anthropic response.content[].signature must be limited to thinking blocks`);
}

const hostedToolCases = [
  ['content_block_fields', 'request.messages[].content[].input', 'server_tool_use'],
  ['content_block_fields', 'request.messages[].content[].tool_use_id', 'web_search_tool_result'],
  ['response_fields', 'response.content[].id', 'server_tool_use'],
  ['response_fields', 'response.content[].name', 'server_tool_use'],
  ['response_fields', 'response.content[].input', 'server_tool_use'],
  ['response_fields', 'response.content[].tool_use_id', 'web_search_tool_result'],
  ['response_fields', 'response.content[].content', 'web_search_tool_result'],
];
for (const [section, path, typeValue] of hostedToolCases) {
  const row = allShapeRows.find((item) => item.protocol === 'anthropic'
    && item.section === section && item.path === path);
  const discriminatorPath = section === 'response_fields'
    ? 'response.content[].type' : 'request.messages[].content[].type';
  const hasCase = row?.typed_discriminator_cases?.discriminator_path === discriminatorPath
    && row.typed_discriminator_cases.cases?.some((entry) => entry.type_value === typeValue
      && entry.predicates?.some((predicate) => predicate.path === discriminatorPath
        && predicate.value === typeValue));
  if (!hasCase) {
    failures.push(`${fieldProfilesRel}: Anthropic hosted tool ${path} must accept ${typeValue}`);
  }
}

const anthropicSourcePath = 'request.messages[].content[].source';
const anthropicContentType = 'request.messages[].content[].type';
const anthropicSourceType = `${anthropicSourcePath}.type`;
const anthropicSourceTypeRow = allShapeRows.find((item) => item.protocol === 'anthropic'
  && item.section === 'content_block_fields' && item.path === anthropicSourceType);
for (const [contentType, sourceType] of [
  ['image', 'url'], ['image', 'base64'], ['document', 'url'], ['document', 'base64'],
]) {
  if (!anthropicSourceTypeRow?.typed_discriminator_cases?.cases?.some((item) =>
    item.type_value === contentType
    && item.predicates?.some((predicate) => predicate.path === anthropicContentType && predicate.value === contentType)
    && item.predicates?.some((predicate) => predicate.path === anthropicSourceType && predicate.value === sourceType))) {
    failures.push(`${fieldProfilesRel}: Anthropic source.type must distinguish ${contentType}/${sourceType}`);
  }
}
const anthropicMediaBranches = [
  ['url', 'image', 'url', 'request.messages[].content[].image_url.url'],
  ['data', 'image', 'base64', 'request.messages[].content[].media.inline_data'],
  ['media_type', 'image', 'base64', 'request.messages[].content[].media.mime_type'],
  ['data', 'document', 'base64', 'request.messages[].content[].file.file_data'],
  ['media_type', 'document', 'base64', 'request.messages[].content[].media.mime_type'],
];
for (const [member, contentType, sourceType, semanticId] of anthropicMediaBranches) {
  const path = `${anthropicSourcePath}.${member}`;
  const row = allShapeRows.find((item) => item.protocol === 'anthropic'
    && item.section === 'content_block_fields' && item.path === path);
  const branch = row?.typed_discriminator_cases?.cases?.find((item) => item.type_value === contentType
    && item.semantic_id === semanticId
    && item.predicates?.some((predicate) => predicate.path === anthropicContentType && predicate.value === contentType)
    && item.predicates?.some((predicate) => predicate.path === anthropicSourceType && predicate.value === sourceType));
  if (!branch) {
    failures.push(`${fieldProfilesRel}: Anthropic media ${path} must map ${contentType}/${sourceType} to ${semanticId}`);
  }
}
for (const [member, contentType, sourceType, forbiddenSemantic] of [
  ['url', 'image', 'url', 'request.messages[].content[].media.inline_data'],
  ['data', 'image', 'base64', 'request.messages[].content[].image_url.url'],
  ['data', 'document', 'base64', 'request.messages[].content[].media.inline_data'],
]) {
  const path = `${anthropicSourcePath}.${member}`;
  const row = allShapeRows.find((item) => item.protocol === 'anthropic'
    && item.section === 'content_block_fields' && item.path === path);
  const wrongBranch = row?.typed_discriminator_cases?.cases?.some((item) => item.type_value === contentType
    && item.semantic_id === forbiddenSemantic
    && item.predicates?.some((predicate) => predicate.path === anthropicSourceType && predicate.value === sourceType));
  if (wrongBranch) {
    failures.push(`${fieldProfilesRel}: Anthropic media ${path} must not map ${contentType}/${sourceType} to ${forbiddenSemantic}`);
  }
}

const parallelToolCandidates = new Set([
  'request.parallel_tool_calls',
  'response.parallel_tool_calls',
  'request.tool_choice.disable_parallel_tool_use',
]);
const identityToolCandidates = new Set([
  'request.tool_choice.name',
  'request.tool_choice.function.name',
  'response.tool_choice.name',
  'response.tool_choice.function.name',
  'request.toolConfig.functionCallingConfig.allowedFunctionNames',
  'request.tool_choice.allowed_function_names',
]);
for (const row of allShapeRows) {
  const key = `${row?.protocol ?? ''}:${row?.section ?? ''}:${row?.path ?? ''}`;
  if (parallelToolCandidates.has(row.path)) {
    if (row.protocol === 'openai_chat' && row.path === 'request.parallel_tool_calls') continue;
    for (const [direction, operatorKey] of Object.entries(row.consumers ?? {})) {
      if (operatorKey !== 'routecodex.v3.field.parallel_tool_calls_value_map@1') {
        failures.push(`${fieldProfilesRel}: ${key} direction ${direction} must use routecodex.v3.field.parallel_tool_calls_value_map@1, got ${operatorKey}`);
        continue;
      }
      if (row.path === 'request.tool_choice.disable_parallel_tool_use') {
        if (!shapeToken(row.params?.inverse_boolean).includes('true')) {
          failures.push(`${fieldProfilesRel}: ${key} inverse_boolean must be enum(true)`);
        }
      } else if (!shapeToken(row.params?.inverse_boolean).includes('false')) {
        failures.push(`${fieldProfilesRel}: ${key} inverse_boolean must be enum(false)`);
      }
    }
  }
  if (identityToolCandidates.has(row.path)) {
    for (const [direction, operatorKey] of Object.entries(row.consumers ?? {})) {
      if (operatorKey !== 'routecodex.v3.field.tool_identity_context@1') {
        failures.push(`${fieldProfilesRel}: ${key} direction ${direction} must use routecodex.v3.field.tool_identity_context@1, got ${operatorKey}`);
      }
    }
  }
}

const pathBindings = new Map();
const pathBindingsByNormalized = new Map();
const extensionPathBindings = new Map();

for (const row of fieldProfiles?.path_consumers ?? []) {
  if (!row?.protocol || !row?.section || !row?.path) {
    failures.push(`${fieldProfilesRel}: path_consumers row missing protocol/section/path`);
    continue;
  }
  const key = `${row.protocol}:${row.section}:${row.path}`;
  if (pathBindings.has(key)) failures.push(`${fieldProfilesRel}: duplicate path_consumer binding ${key}`);
  const normalizedKey = `${normalizedProtocol(row.protocol)}:${normalizedPath(row.path)}`;
  if (pathBindingsByNormalized.has(normalizedKey)) {
    failures.push(`${fieldProfilesRel}: duplicate normalized path_consumer binding ${normalizedKey}`);
  }
  pathBindingsByNormalized.set(normalizedKey, row);
  if (row?.structure_only !== true) {
    for (const direction of requiredDirections(row.section)) {
      if (!row.consumers?.[direction]) {
        failures.push(`${fieldProfilesRel}: path_consumer binding ${key} missing required consumer direction ${direction}`);
      }
    }
    const allowed = requiredDirections(row.section);
    for (const direction of Object.keys(row.consumers ?? {})) {
      if (!allowed.has(direction)) {
        failures.push(`${fieldProfilesRel}: path_consumer binding ${key} declares wrong direction ${direction} for section ${row.section}`);
      }
    }
  }
  pathBindings.set(key, row);
}

for (const row of fieldProfiles?.extension_path_consumers ?? []) {
  if (!row?.path || !row?.protocol || !row?.section) {
    failures.push(`${fieldProfilesRel}: extension_path_consumers row missing path/protocol/section`);
    continue;
  }
  const key = `${row.protocol}:${row.section}:${row.path}`;
  if (extensionPathBindings.has(key)) failures.push(`${fieldProfilesRel}: duplicate extension path_consumer binding ${key}`);
  extensionPathBindings.set(key, row);
}

const sourceInventory = semanticMatrix?.source_inventory ?? {};
const anthropicBlockTypes = new Set([
  'text', 'image', 'document', 'tool_use', 'tool_result', 'thinking',
  'redacted_thinking', 'server_tool_use', 'web_search_tool_result',
  'web_fetch_tool_result', 'code_execution_tool_result',
  'bash_code_execution_tool_result', 'text_editor_code_execution_tool_result',
  'tool_search_tool_result', 'container_upload', 'mid_conv_system',
]);
function isSyntheticAnthropicBlockPath(pathValue) {
  const prefix = 'request.messages[].content[].';
  if (!String(pathValue).startsWith(prefix)) return false;
  const suffix = String(pathValue).slice(prefix.length);
  const firstDot = suffix.indexOf('.');
  return firstDot >= 0 && anthropicBlockTypes.has(suffix.slice(0, firstDot));
}
for (const pathValue of sourceInventory?.anthropic?.content_block_fields ?? []) {
  if (isSyntheticAnthropicBlockPath(pathValue)) {
    failures.push(`${fieldProfilesRel}: Anthropic raw source path ${pathValue} contains a synthetic block-type segment`);
  }
}
for (const row of allShapeRows) {
  if (row.protocol !== 'anthropic' || row.section !== 'content_block_fields') continue;
  for (const pathValue of [row.path, ...(row.shape_children ?? [])]) {
    if (isSyntheticAnthropicBlockPath(pathValue)) {
      failures.push(`${fieldProfilesRel}: Anthropic path_consumer ${pathValue} contains a synthetic block-type segment`);
    }
  }
}
const matrixProtocols = new Set(Object.keys(sourceInventory));
const sourcePathKeys = new Set();
const sourcePathKeysByNormalized = new Map();
for (const protocol of ['responses', 'openai_chat', 'anthropic', 'gemini']) {
  const sections = sourceInventory[protocol] ?? {};
  for (const [section, rows] of Object.entries(sections)) {
    if (!Array.isArray(rows) || rows.length === 0) continue;
    for (const row of rows) {
      if (!String(row ?? '').trim()) continue;
      const pathKey = `${protocol}:${section}:${row}`;
      sourcePathKeys.add(pathKey);
      const normalized = `${normalizedProtocol(protocol)}:${normalizedPath(row)}`;
      if (!sourcePathKeysByNormalized.has(normalized)) sourcePathKeysByNormalized.set(normalized, []);
      sourcePathKeysByNormalized.get(normalized).push(pathKey);
      if (!pathBindings.has(pathKey) && ![...pathBindings.values()].some((binding) => normalizedProtocol(binding.protocol) === normalizedProtocol(protocol) && normalizedPath(binding.path) === normalizedPath(row) && binding.structure_only !== true)) {
        failures.push(`${fieldProfilesRel}: matrix path ${pathKey} has no path_consumer binding`);
      }
    }
  }
}

// Inbound field bindings must name paths from the protocol source inventory.
// Outbound bindings intentionally read canonical Chat paths, so they are not
// checked against client/provider wire inventories.
for (const row of allRows) {
  const protocol = normalizedProtocol(row?.protocol);
  const inventoryPaths = new Set(
    Object.values(sourceInventory?.[protocol] ?? {}).flatMap((paths) => Array.isArray(paths) ? paths : []),
  );
  for (const direction of ['client_request_to_chat', 'provider_response_to_chat']) {
    const binding = row?.params?.direction_bindings?.[direction];
    if (!binding?.source) continue;
    if (!inventoryPaths.has(binding.source)) {
      failures.push(
        `${fieldProfilesRel}: ${row?.protocol ?? ''}:${row?.section ?? ''}:${row?.path ?? ''} direction_binding ${direction} source ${binding.source} is not in protocol source inventory`,
      );
    }
  }
}

for (const row of allShapeRows) {
  if (row?.structure_only !== true || row?.union_shape !== true) continue;
  const parentProtocol = normalizedProtocol(row.protocol);
  const parentSection = row.section;
  const children = new Set(Array.isArray(row.shape_children) ? row.shape_children : []);
  const parentAncestor = ancestorPath(row.path);
  for (const protocol of ['responses', 'openai_chat', 'anthropic', 'gemini']) {
    if (normalizedProtocol(protocol) !== parentProtocol) continue;
    const sections = sourceInventory[protocol] ?? {};
    for (const [section, rows] of Object.entries(sections)) {
      if (section !== parentSection) continue;
      if (!Array.isArray(rows)) continue;
      for (const sourcePath of rows) {
        if (!String(sourcePath ?? '').trim()) continue;
        if (!ancestorPath(sourcePath).startsWith(`${parentAncestor}.`)) continue;
        if (!children.has(sourcePath)) {
          failures.push(`${fieldProfilesRel}: union parent ${parentProtocol}:${parentSection}:${row.path} missing source inventory child row ${protocol}:${section}:${sourcePath}`);
        }
      }
    }
  }
}

for (const row of fieldProfiles?.path_consumers ?? []) {
  const key = `${row?.protocol}:${row?.section}:${row?.path}`;
  const isDuplicateSectionAlias = sourcePathKeysByNormalized.has(`${normalizedProtocol(row?.protocol)}:${normalizedPath(row?.path)}`);
  if (!sourcePathKeys.has(key) && !isDuplicateSectionAlias) {
    const overlapping = [...sourcePathKeys].some((sourceKey) => sourceKey.startsWith(`${key}.`));
    const detail = overlapping ? ` overlaps a proven matrix path without a source row` : ` has no matrix source row`;
    failures.push(`${fieldProfilesRel}: unknown path_consumer binding ${key}${detail}`);
  }
}

for (const fold of fieldProfiles?.fold_contract?.registered_folds ?? []) {
  const targetProtocol = fold?.params?.target_protocol;
  if (targetProtocol) {
    const raw = String(targetProtocol);
    const protocolNames = raw.startsWith('enum(') && raw.endsWith(')')
      ? raw.slice('enum('.length, -1).split(',').map((p) => p.trim())
      : [raw];
    for (const name of protocolNames) {
      if (!matrixProtocols.has(name) && !allowedParamTypes.has(name)) {
        failures.push(`${fieldProfilesRel}: fold ${fold.operator}@${fold.operator_version} mixes unknown target protocol ${name}`);
      }
    }
  }
}

const extensionSuperset = semanticMatrix?.extended_openai_chat_semantic_superset;
const extensionSourcePathKeys = new Set();
const standardByNormalized = new Map();
for (const row of fieldProfiles?.path_consumers ?? []) {
  const key = `${normalizedProtocol(row.protocol)}:${normalizedPath(row.path)}`;
  if (!standardByNormalized.has(key)) standardByNormalized.set(key, row);
}
if (extensionSuperset && Array.isArray(extensionSuperset.fields)) {
  for (const field of extensionSuperset.fields) {
    const pathKey = `openai_chat_extension:extended_superset:${field.extended_openai_chat_field ?? ''}`;
    if (!pathKey.endsWith(':')) extensionSourcePathKeys.add(pathKey);
    if (!field?.direction) continue;
    if (field.mapping_status === 'edge_only' || field.direction === 'edge') continue;
    if (!extensionPathBindings.has(pathKey)) {
      failures.push(`${fieldProfilesRel}: extended superset field ${field.extended_openai_chat_field ?? ''} has no extension_path_consumer binding`);
    }
  }
}

for (const row of fieldProfiles?.extension_path_consumers ?? []) {
  const key = `${row?.protocol}:${row?.section}:${row?.path}`;
  if (!extensionSourcePathKeys.has(key)) {
    failures.push(`${fieldProfilesRel}: unknown extension_path_consumer binding ${key} has no extended superset source row`);
  }
  const normalizedKey = `${normalizedProtocol(row.protocol)}:${normalizedPath(row.path)}`;
  const standardTarget = standardByNormalized.get(normalizedKey);
  if (standardTarget && !row?.alias_of) {
    failures.push(`${fieldProfilesRel}: extension row ${key} duplicates standard binding; set alias_of to ${standardTarget.protocol}:${standardTarget.path}`);
    continue;
  }
  if (row?.alias_of) {
    const target = standardTarget;
    if (!target) {
      failures.push(`${fieldProfilesRel}: extension alias ${key} alias_of points to missing standard binding ${row.alias_of}`);
      continue;
    }
    if (row.alias_of !== `${target.protocol}:${target.path}`) {
      failures.push(`${fieldProfilesRel}: extension alias ${key} alias_of ${row.alias_of} must equal standard binding ${target.protocol}:${target.path}`);
      continue;
    }
    if (Object.keys(row.consumers ?? {}).length > 0) {
      failures.push(`${fieldProfilesRel}: extension alias ${key} must not declare consumers`);
    }
    continue;
  }
  if (standardByNormalized.has(normalizedKey)) {
    const target = standardByNormalized.get(normalizedKey);
    const mismatch = ['client_request_to_chat', 'chat_to_provider', 'provider_response_to_chat', 'chat_to_client_response'].filter((direction) => {
      const ext = row.consumers?.[direction];
      const std = target.consumers?.[direction];
      return ext || std ? ext !== std : false;
    });
    if (mismatch.length) {
      failures.push(`${fieldProfilesRel}: extension alias ${key} duplicates standard binding with different operators for ${mismatch.join(',')}`);
    }
  }
}

const foldOperators = (fieldProfiles?.fold_contract?.registered_folds ?? []).map((fold) => `${fold.operator}@${fold.operator_version}`);
for (const fold of foldOperators) {
  if (!operatorRegistry.has(fold) && !fieldOperatorLibrary.has(fold)) {
    failures.push(`${fieldProfilesRel}: fold ${fold} not in operator_registry or field_operator_library`);
  }
}
for (const fold of fieldProfiles?.fold_contract?.registered_folds ?? []) {
  if (!fold?.finalize_operator || !fold?.finalize_position) {
    failures.push(`${fieldProfilesRel}: fold ${fold?.operator}@${fold?.operator_version} must declare one finalize operator and position`);
    continue;
  }
  const finalizeKey = fold.finalize_operator;
  if (!operatorRegistry.has(finalizeKey) && !fieldOperatorLibrary.has(finalizeKey)) {
    failures.push(`${fieldProfilesRel}: fold ${fold.operator}@${fold.operator_version} finalize_operator ${finalizeKey} not in operator_registry or field_operator_library`);
  }
}

const lifecycleManifest = loadYaml('docs/architecture/manifests/v3.operation_runner.lifecycle.manifest.yml');
// Recovery leaves at Error05; the terminal projection must not become a
// retry dependency. Check the declared consumer edge, not source spelling.
const errorDecisionContract = (mainlineMap.chains ?? [])
  .find((chain) => chain.chain_id === 'v3.operation_runner.dagpipe.error')
  ?.error_execution_decision;
if ((errorDecisionContract?.retry?.consumers ?? []).includes('ErrorErr06ClientProjected')) {
  failures.push('v3-mainline-call-map.yml: recoverable Error05 decision must not invoke Error06');
}
if (!(errorDecisionContract?.terminal_client_error?.consumers ?? []).includes('ErrorErr06ClientProjected')) {
  failures.push('v3-mainline-call-map.yml: terminal Error05 decision must reach Error06');
}
if (lifecycleManifest.field_profiles !== fieldProfilesRel) {
  failures.push(`v3.operation_runner.lifecycle.manifest.yml: field_profiles must be ${fieldProfilesRel}`);
}
if (!lifecycleManifest.field_walker_contract) failures.push('v3.operation_runner.lifecycle.manifest.yml: missing field_walker_contract');

const resourceIds = new Set((resourceMap.resources ?? []).map((r) => r.resource_id));
for (const id of [
  'v3.operation_runner.dagpipe_manifest',
  'v3.operation_runner.operator_registry',
  'v3.operation_runner.execution_mode',
  'v3.operation_runner.request_inverse_context',
  'v3.operation_runner.attempt_projection_context',
  'v3.operation_runner.tool_thinking_turn_context',
  'v3.operation_runner.response_tool_binding',
  'v3.operation_runner.metadata_center_control',
]) {
  if (!resourceIds.has(id)) failures.push(`missing resource ${id}`);
}

const chainIds = new Set((mainlineMap.chains ?? []).map((c) => c.chain_id));
for (const id of ['v3.operation_runner.dagpipe.request', 'v3.operation_runner.dagpipe.response', 'v3.operation_runner.dagpipe.error']) {
  if (!chainIds.has(id)) {
    failures.push(`missing mainline chain ${id}`);
  }
}

const designFeature = (verificationMap.features ?? []).find((f) => f.feature_id === 'v3.unified_operation_runner_design');
if (!designFeature) failures.push('verification map missing v3.unified_operation_runner_design');
else if (!(designFeature.required_gates ?? []).includes('npm run verify:v3-operation-runner-dagpipe')) {
  failures.push('verification map feature missing required gate npm run verify:v3-operation-runner-dagpipe');
}

const requestGraph = JSON.parse(fs.readFileSync(path.join(root, requestGraphRel), 'utf8'));
const requestChain = (mainlineMap.chains ?? []).find((chain) => chain.chain_id === 'v3.operation_runner.dagpipe.request');
const captureNode = (requestGraph.nodes ?? []).find((node) => node.id === 'capture_client_json');
if (!captureNode) {
  failures.push(`${requestGraphRel}: missing capture_client_json node`);
} else {
  const captureReads = captureNode.resources?.reads ?? [];
  const captureWrites = captureNode.resources?.writes ?? [];
  for (const forbidden of ['v3.operation_runner.metadata_center_control', 'v3.operation_runner.request_origin_kind']) {
    if (captureReads.includes(forbidden) || captureWrites.includes(forbidden)) {
      failures.push(`${requestGraphRel}: capture_client_json must not access ${forbidden}`);
    }
  }
  if (captureWrites.length > 0) {
    failures.push(`${requestGraphRel}: pure capture_client_json must not declare control-resource writes`);
  }
}

const captureNormalizeEdges = (requestGraph.edges ?? []).filter(
  (edge) => edge?.from === 'capture_client_json' && edge?.to === 'normalize_request_losslessly',
);
if (captureNormalizeEdges.length !== 1 || captureNormalizeEdges[0]?.arc_id !== 'client-json') {
  failures.push(`${requestGraphRel}: missing or malformed capture_client_json -> normalize_request_losslessly edge (arc client-json)`);
}

const requestCaptureNormalizeMapEdge = (requestChain?.edges ?? []).find(
  (edge) => edge?.from_node === 'V3OperationRunnerCaptureClientJson' && edge?.to_node === 'V3OperationRunnerNormalizeRequest',
);
if (!requestCaptureNormalizeMapEdge) {
  failures.push('v3-mainline-call-map.yml: v3.operation_runner.dagpipe.request missing capture_client_json -> normalize_request_losslessly caller edge');
} else {
  const normalizationBinding = {
    status: 'runtime_bound',
    caller_symbol: 'run_v3_relay_request_ingress',
    caller_file: 'v3/crates/routecodex-v3-runtime/src/operation_runner/request_ingress.rs',
    callee_symbol: 'build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01',
    callee_file: 'v3/crates/routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs',
  };
  for (const [field, expected] of Object.entries(normalizationBinding)) {
    if (requestCaptureNormalizeMapEdge[field] !== expected) {
      failures.push(`v3-mainline-call-map.yml: v3-op-runner-req-01 ${field} must bind the existing lossless normalization caller`);
    }
  }
}

const captureEntry = requestChain?.entry_contract?.first_delivery_binding;
const captureSlice = captureEntry?.dagpipe_slice;
if (!['design_review_pending', 'runtime_bound'].includes(captureEntry?.status)) {
  failures.push('v3-mainline-call-map.yml: capture first delivery must declare its binding status');
}
if (captureEntry?.status === 'runtime_bound') {
  const symbol = 'execute_v3_operation_runner_request_capture_client_json';
  for (const [rel, start, boundary] of [
    ['v3/crates/routecodex-v3-server/src/endpoint_handlers.rs',
      'pub(crate) async fn pending_endpoint_after_json_parse_inner(',
      'V3EntryProtocolExecutionMode::Direct'],
    ['v3/crates/routecodex-v3-server/src/websocket.rs',
      'pub(crate) async fn handle_responses_websocket_message_with_mode(',
      'match effective_execution_mode'],
  ]) {
    const source = fs.readFileSync(path.join(root, rel), 'utf8');
    const functionStart = source.indexOf(start);
    const dispatch = source.indexOf(boundary, functionStart);
    const beforeDispatch = functionStart < 0 || dispatch < 0 ? '' : source.slice(functionStart, dispatch);
    if (beforeDispatch.split(symbol).length - 1 !== 1) {
      failures.push(`${rel}: ${symbol} must be called exactly once before Direct/Relay dispatch`);
    }
  }
}
const captureSliceContract = {
  source_graph: requestGraphRel,
  selected_node: 'capture_client_json',
  node_selection: 'selected_node_and_transitive_ancestors',
  input_arc: 'source-request',
  output_arc: 'client-json',
  derived_graph_id: 'v3.operation_runner.request.capture_client_json',
  graph_version: 'inherited_from_source_graph',
  runtime_owner: 'RuntimeRequestGraphEntry',
  compile_api: 'pipeline_runtime::compile',
  run_api: 'pipeline_runtime::Runtime::run',
  unregistered_operator: 'compile_failure_enters_error_err01',
};
if (!captureSlice) {
  failures.push('v3-mainline-call-map.yml: first delivery missing deterministic capture DAGpipe slice contract');
} else {
  for (const [field, expected] of Object.entries(captureSliceContract)) {
    if (captureSlice[field] !== expected) {
      failures.push(`v3-mainline-call-map.yml: capture dagpipe_slice.${field} must be ${expected}`);
    }
  }
  if (captureNode && (captureNode.inputs?.length !== 1
    || captureNode.inputs[0] !== captureSlice.input_arc
    || captureNode.output?.id !== captureSlice.output_arc)) {
    failures.push(`${requestGraphRel}: capture dagpipe_slice must preserve the canonical node input/output ARC contract`);
  }
}

const requestNodesById = new Map((requestGraph.nodes ?? []).map((node) => [node.id, node]));
const runtimeSource = 'v3/crates/routecodex-v3-runtime/src';
const directRequestBindings = [
  ['normalize_request_losslessly', 'run_v3_direct_request_ingress',
    [
      ['kernel.rs', 'v3_direct_core::execute_v3_direct_runtime_kernel_core_resident::<V3ResponsesDirectCodec, T>('],
      'kernel/v3_direct_core.rs',
      'kernel/direct_protocol_plan.rs',
    ]],
  ['govern_chat_request', 'govern_v3_direct_request',
    [
      'hooks.rs',
      'kernel/v3_direct_protocol_codec.rs',
      ['kernel/v3_direct_gemini_codec.rs', 'v3_direct_protocol_codec::prepare_direct_tool_thinking_at_req04('],
    ]],
  ['project_standard_provider_request', 'run_direct_provider_request_outbound',
    [
      ['hooks.rs', '(self.request_hooks)().run('],
      ['kernel/v3_direct_core.rs', 'C::request_hooks().run('],
      'operation_runner/provider_request.rs',
    ]],
];
const requestStages = requestChain?.entry_contract?.candidate_stage_bindings?.request_stages ?? [];
for (const [node, symbol, callers] of directRequestBindings) {
  const binding = requestStages.find((stage) => stage.node === node);
  if (binding?.direct_consumer_symbol !== symbol) {
    failures.push(`v3-mainline-call-map.yml: ${node} must declare Direct consumer ${symbol}`);
    continue;
  }
  for (const caller of callers) {
    const [source, call] = Array.isArray(caller) ? caller : [caller, symbol + '('];
    const rel = `${runtimeSource}/${source}`;
    const file = path.join(root, rel);
    if (!binding.direct_callers?.includes(rel)
        || !fs.existsSync(file)
        || !fs.readFileSync(file, 'utf8').includes(call)) {
      failures.push(`${rel}: Direct request must call ${symbol} for ${node}`);
    }
  }
}

const requestStageArcContract = [
  {
    nodeId: 'resolve_target',
    inputs: ['canonical-request'],
    outputId: 'target-resolved-request',
    schemaRef: 'v3.operation_runner.arc.target_resolved_request',
  },
  {
    nodeId: 'plan_execution',
    inputs: ['target-resolved-request'],
    outputId: 'execution-planned-request',
    schemaRef: 'v3.operation_runner.arc.execution_planned_request',
  },
  {
    nodeId: 'govern_chat_request',
    inputs: ['execution-planned-request'],
    outputId: 'governed-request',
    schemaRef: 'v3.operation_runner.arc.governed_request',
  },
];
for (const contract of requestStageArcContract) {
  const node = requestNodesById.get(contract.nodeId);
  if (!node) {
    failures.push(`${requestGraphRel}: missing ${contract.nodeId} node`);
    continue;
  }
  const inputsMatch = node.inputs?.length === contract.inputs.length
    && node.inputs.every((arcId, index) => arcId === contract.inputs[index]);
  if (!inputsMatch) {
    failures.push(`${requestGraphRel}: ${contract.nodeId} inputs must be [${contract.inputs.join(', ')}]`);
  }
  if (node.output?.id !== contract.outputId || node.output?.schema_ref !== contract.schemaRef) {
    failures.push(`${requestGraphRel}: ${contract.nodeId} output must be ${contract.outputId} (${contract.schemaRef})`);
  }
}

for (const expected of [
  { from: 'normalize_request_losslessly', to: 'resolve_target', arcId: 'canonical-request' },
  { from: 'resolve_target', to: 'plan_execution', arcId: 'target-resolved-request' },
  { from: 'plan_execution', to: 'govern_chat_request', arcId: 'execution-planned-request' },
]) {
  const edges = (requestGraph.edges ?? []).filter(
    (edge) => edge?.from === expected.from && edge?.to === expected.to,
  );
  if (edges.length !== 1 || edges[0]?.arc_id !== expected.arcId) {
    failures.push(`${requestGraphRel}: missing or malformed ${expected.from} -> ${expected.to} edge (arc ${expected.arcId})`);
  }
}

const normalizePlanGraphEdges = (requestGraph.edges ?? []).filter(
  (edge) => edge?.from === 'normalize_request_losslessly' && edge?.to === 'plan_execution',
);
if (normalizePlanGraphEdges.length !== 0) {
  failures.push(`${requestGraphRel}: canonical-request bypass normalize_request_losslessly -> plan_execution must be absent`);
}

const requestNormalizePlanMapEdges = (requestChain?.edges ?? []).filter(
  (edge) => edge?.from_node === 'V3OperationRunnerNormalizeRequest' && edge?.to_node === 'V3OperationRunnerPlanExecution',
);
if (requestNormalizePlanMapEdges.length !== 0) {
  failures.push('v3-mainline-call-map.yml: canonical-request bypass normalize_request_losslessly -> plan_execution must be absent');
}

for (const expected of [
  { stepId: 'v3-op-runner-req-03', from: 'V3OperationRunnerResolveTarget', to: 'V3OperationRunnerPlanExecution' },
  { stepId: 'v3-op-runner-req-04', from: 'V3OperationRunnerPlanExecution', to: 'V3OperationRunnerGovernChatRequest' },
]) {
  const edge = (requestChain?.edges ?? []).find(
    (candidate) => candidate?.from_node === expected.from && candidate?.to_node === expected.to,
  );
  if (!edge) {
    failures.push(`v3-mainline-call-map.yml: v3.operation_runner.dagpipe.request missing ${expected.from} -> ${expected.to} caller edge`);
    continue;
  }
  if (edge.step_id !== expected.stepId || edge.status !== 'runtime_bound') {
    failures.push(`v3-mainline-call-map.yml: ${expected.stepId} must be runtime_bound`);
  }
  for (const field of ['caller_symbol', 'caller_file', 'callee_symbol', 'callee_file']) {
    if (!edge[field] || edge[field] === 'pending') {
      failures.push(`v3-mainline-call-map.yml: ${expected.stepId} must bind ${field} (cannot be pending)`);
    }
  }
}

const errorGraphRel = 'docs/architecture/dagpipe/v3.operation_runner.error.graph.json';
const errorGraph = JSON.parse(fs.readFileSync(path.join(root, errorGraphRel), 'utf8'));
const canonicalErrorStages = [
  {
    nodeId: 'error_err01_source_raised',
    operator: 'routecodex.v3.error.err01_source_raised',
    input: 'source-failure',
    output: 'error-source',
    schemaRef: 'v3.operation_runner.arc.error_source',
  },
  {
    nodeId: 'error_err02_classified',
    operator: 'routecodex.v3.error.err02_classified',
    input: 'error-source',
    output: 'error-classified',
    schemaRef: 'v3.operation_runner.arc.error_classified',
  },
  {
    nodeId: 'error_err03_target_local_action',
    operator: 'routecodex.v3.error.err03_target_local_action',
    input: 'error-classified',
    output: 'error-target-local-action',
    schemaRef: 'v3.operation_runner.arc.error_target_local_action',
  },
  {
    nodeId: 'error_err04_target_exhaustion',
    operator: 'routecodex.v3.error.err04_target_exhaustion',
    input: 'error-target-local-action',
    output: 'error-target-exhaustion',
    schemaRef: 'v3.operation_runner.arc.error_target_exhaustion',
  },
  {
    nodeId: 'error_err05_execution_decision',
    operator: 'routecodex.v3.error.err05_execution_decision',
    input: 'error-target-exhaustion',
    output: 'error-execution-decision',
    schemaRef: 'v3.operation_runner.arc.error_execution_decision',
  },
  {
    nodeId: 'error_err06_client_projected',
    operator: 'routecodex.v3.error.err06_client_projected',
    input: 'error-execution-decision',
    output: 'internal-error-outcome',
    schemaRef: 'v3.operation_runner.arc.error_client_projected',
  },
];
if ((errorGraph.inputs ?? []).length !== 1 || errorGraph.inputs[0]?.id !== 'source-failure') {
  failures.push(`${errorGraphRel}: canonical Error graph must have one source-failure input`);
}
if ((errorGraph.outputs ?? []).length !== 1 || errorGraph.outputs[0] !== 'internal-error-outcome') {
  failures.push(`${errorGraphRel}: canonical Error graph must have one internal-error-outcome output`);
}
const errorNodes = new Map((errorGraph.nodes ?? []).map((node) => [node.id, node]));
const actualErrorNodeIds = (errorGraph.nodes ?? []).map((node) => node?.id ?? '');
if (actualErrorNodeIds.length !== canonicalErrorStages.length
  || actualErrorNodeIds.some((nodeId, index) => nodeId !== canonicalErrorStages[index].nodeId)) {
  failures.push(`${errorGraphRel}: nodes must be exactly the six canonical Error stages in Err01..Err06 order`);
}
for (const stage of canonicalErrorStages) {
  const node = errorNodes.get(stage.nodeId);
  if (!node) {
    failures.push(`${errorGraphRel}: missing canonical Error node ${stage.nodeId}`);
    continue;
  }
  if (node.operator !== stage.operator || node.operator_version !== '1') {
    failures.push(`${errorGraphRel}: ${stage.nodeId} must bind ${stage.operator}@1`);
  }
  if (node.inputs?.length !== 1 || node.inputs[0] !== stage.input) {
    failures.push(`${errorGraphRel}: ${stage.nodeId} inputs must be [${stage.input}]`);
  }
  if (node.output?.id !== stage.output || node.output?.schema_ref !== stage.schemaRef) {
    failures.push(`${errorGraphRel}: ${stage.nodeId} output must be ${stage.output} (${stage.schemaRef})`);
  }
}
const expectedErrorEdges = canonicalErrorStages.slice(0, -1).map((stage, index) => ({
  from: stage.nodeId,
  to: canonicalErrorStages[index + 1].nodeId,
  arcId: stage.output,
}));
const actualErrorEdges = errorGraph.edges ?? [];
if (actualErrorEdges.length !== expectedErrorEdges.length) {
  failures.push(`${errorGraphRel}: canonical Error graph must have exactly ${expectedErrorEdges.length} sequential edges`);
}
for (const expected of expectedErrorEdges) {
  const matches = actualErrorEdges.filter((edge) => edge?.from === expected.from && edge?.to === expected.to);
  if (matches.length !== 1 || matches[0]?.arc_id !== expected.arcId) {
    failures.push(`${errorGraphRel}: missing or malformed ${expected.from} -> ${expected.to} edge (arc ${expected.arcId})`);
  }
}
const expectedErrorResources = {
  error_err01_source_raised: {
    reads: [],
    writes: ['v3.error.chain'],
  },
  error_err02_classified: {
    reads: ['v3.error.chain'],
    writes: ['v3.error.chain'],
  },
  error_err03_target_local_action: {
    reads: [
      'v3.error.chain',
      'v3.target.candidate_set',
      'v3.target.active_key_attempt',
      'v3.target.active_key_state',
      'v3.provider.availability_projection',
    ],
    writes: [
      'v3.error.chain',
      'v3.error.action_plan',
      'v3.target.active_key_state',
    ],
  },
  error_err04_target_exhaustion: {
    reads: ['v3.error.chain', 'v3.error.action_plan'],
    writes: ['v3.error.chain', 'v3.error.exhaustion_decision'],
  },
  error_err05_execution_decision: {
    reads: ['v3.error.chain', 'v3.error.exhaustion_decision'],
    writes: ['v3.error.chain', 'v3.error.execution_decision'],
  },
  error_err06_client_projected: {
    reads: ['v3.error.chain', 'v3.error.execution_decision'],
    writes: [
      'v3.error.client_projection_candidate',
      'v3.error.final_external_http_projection_eligibility',
    ],
  },
};
for (const [nodeId, expected] of Object.entries(expectedErrorResources)) {
  const node = errorNodes.get(nodeId);
  if (!node) {
    failures.push(`${errorGraphRel}: missing error node ${nodeId}`);
    continue;
  }
  const actualReads = node?.resources?.reads ?? [];
  const actualWrites = node?.resources?.writes ?? [];
  const missingReads = expected.reads.filter((resource) => !actualReads.includes(resource));
  const missingWrites = expected.writes.filter((resource) => !actualWrites.includes(resource));
  const extraReads = actualReads.filter((resource) => !expected.reads.includes(resource));
  const extraWrites = actualWrites.filter((resource) => !expected.writes.includes(resource));
  if (missingReads.length || missingWrites.length || extraReads.length || extraWrites.length) {
    failures.push(
      `${errorGraphRel}: node ${nodeId} typed resources mismatch`
      + ` (missing reads: ${missingReads.join(',') || 'none'}`
      + `, missing writes: ${missingWrites.join(',') || 'none'}`
      + `, extra reads: ${extraReads.join(',') || 'none'}`
      + `, extra writes: ${extraWrites.join(',') || 'none'})`,
    );
  }
}

const terminalCleanupEvents = new Set(Object.keys(lifecycleManifest?.typed_cleanup_events?.attempt_cleanup?.consumes ?? {}));
for (const terminal of ['terminal_client_error', 'cancel', 'disconnect']) {
  if (!terminalCleanupEvents.has(terminal)) {
    failures.push(`v3.operation_runner.lifecycle.manifest.yml: attempt_cleanup must cover ${terminal}`);
  }
}
const disconnectTerminal = (lifecycleManifest.lifecycle_terminals ?? []).find((entry) => entry?.name === 'disconnect');
if (!disconnectTerminal) {
  failures.push('v3.operation_runner.lifecycle.manifest.yml: missing disconnect lifecycle terminal');
} else {
  const disconnectText = `${disconnectTerminal.condition ?? ''} ${disconnectTerminal.release ?? ''}`;
  if (!/before the first committed client frame/.test(disconnectText) || !/after accepted frames/.test(disconnectText)) {
    failures.push('v3.operation_runner.lifecycle.manifest.yml: disconnect must cover pre-first-frame and post-frame disconnects');
  }
  if (!/RuntimeAttemptCleanup releases/.test(disconnectText) || !/RuntimeRequestFinalizer releases request scope/.test(disconnectText)) {
    failures.push('v3.operation_runner.lifecycle.manifest.yml: disconnect must release attempt scope before request scope');
  }
}

const cancelTerminal = (lifecycleManifest.lifecycle_terminals ?? []).find((entry) => entry?.name === 'cancel');
const cancelRelease = cancelTerminal?.release ?? '';
if (!/RuntimeAttemptCleanup releases/.test(cancelRelease) || !/RuntimeRequestFinalizer then releases request-scoped control slots/.test(cancelRelease)) {
  failures.push('v3.operation_runner.lifecycle.manifest.yml: cancel must release attempt scope before request scope');
}

const failureTerminal = (lifecycleManifest.lifecycle_terminals ?? []).find((entry) => entry?.name === 'failure');
const failureRelease = failureTerminal?.release ?? '';
if (!/terminal_client_error terminates transport without client commit through Server\/SSE and then RuntimeAttemptCleanup/.test(failureRelease) || !/RuntimeRequestFinalizer releases request scope/.test(failureRelease)) {
  failures.push('v3.operation_runner.lifecycle.manifest.yml: terminal_client_error must release attempt scope before request scope');
}

if (failures.length) {
  console.error('[verify:v3-operation-runner-dagpipe] failed');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log('[verify:v3-operation-runner-dagpipe] ok');
console.log(`- required graphs: ${requiredGraphs.length}`);
console.log(`- operator_version checks: passed`);
