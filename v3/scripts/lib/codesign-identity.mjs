#!/usr/bin/env node
// Unique macOS code-signing owner for V3 build/install/pack entries.
//
// Policy is declared as data (`IDENTITY_PREFERENCES` + `SELECTION_RULES`); the
// functional core (`selectCodesignIdentity` / `verifySignerEvidence`) is pure and
// IO-free, and the shell (`resolveCodesignIdentity` / `signExecutable` /
// `verifySignedExecutable`) is the only place that reads
// `security find-identity`, runs `codesign` and runs `spctl`.
//
// Fail-closed rules: ad-hoc (`codesign -s -`), unmatched or ambiguous keychain
// identity, broken Apple certificate chain, signer/Team mismatch with the
// selected identity and failed strict verification are errors, never silent
// downgrades. Non-darwin platforms keep their unsigned behavior.

import { spawnSync } from 'node:child_process';
import { X509Certificate } from 'node:crypto';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const v3Root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

export const IDENTITY_OVERRIDE_ENV = 'RCC_CODESIGN_IDENTITY';

// Ordered preference. `match` is an exact, case-sensitive test against the name
// printed by `security find-identity -v -p codesigning`; no personal value is
// hard-coded, the keychain listing is the only source of identities.
export const IDENTITY_PREFERENCES = [
  { id: 'apple-development', label: 'Apple Development', match: (name) => name.startsWith('Apple Development: ') },
  { id: 'developer-id-application', label: 'Developer ID Application', match: (name) => name.startsWith('Developer ID Application: ') },
];

// `override` is only consulted when IDENTITY_OVERRIDE_ENV is non-empty and must
// match exactly one valid keychain identity. Its outcome is terminal: a bad
// override fails closed instead of falling back to a preference.
export const SELECTION_RULES = [
  { id: 'override-identity', source: 'override', terminal: true, applies: (input) => input.override.length > 0 },
  ...IDENTITY_PREFERENCES.map((preference) => ({
    id: preference.id,
    source: 'preference',
    terminal: false,
    preference,
    applies: () => true,
  })),
];

// Identity classes the signer may use, with the exact evidence each must show.
export const SIGNER_EXPECTATIONS = [
  {
    id: 'apple-development',
    matchesIdentityName: (name) => name.startsWith('Apple Development: '),
    leafAuthority: (authority) => authority.startsWith('Apple Development: '),
    leafLabel: 'Apple Development',
  },
  {
    id: 'developer-id-application',
    matchesIdentityName: (name) => name.startsWith('Developer ID Application: '),
    leafAuthority: (authority) => authority.startsWith('Developer ID Application: '),
    leafLabel: 'Developer ID Application',
  },
];

export const IDENTITY_LIST_ARGS = ['find-identity', '-v', '-p', 'codesigning'];
export const CODESIGN_BASE_ARGS = ['-f', '--timestamp=none'];
export const CODESIGN_VERIFY_ARGS = ['--verify', '--strict', '--verbose=2'];
export const CODESIGN_DISPLAY_ARGS = ['-dvvv'];
export const SPCTL_ASSESS_ARGS = ['-a', '-vv', '-t', 'exec'];
export const APPLE_DEVELOPMENT_OID = '1.2.840.113635.100.6.1.12';
export const ADHOC_TEAM_ID = 'not set';

const IDENTITY_LINE = /^\s*\d+\)\s+([0-9A-F]{40})\s+"(.+)"\s*$/u;
const APPLE_ROOT = /^Apple (Root CA|Root CA - G2|Root CA - G3)$/u;
const APPLE_INTERMEDIATE = /^Apple Worldwide Developer Relations /u;
const TEAM_ID = /^[A-Z0-9]{10}$/u;

function commandResult(command, args, run) {
  const result = run(command, args, { cwd: v3Root, encoding: 'utf8' });
  return {
    command,
    args,
    status: Number.isInteger(result.status) ? result.status : null,
    stdout: String(result.stdout ?? ''),
    stderr: String(result.stderr ?? ''),
    error: result.error ? result.error.message : '',
    ok: !result.error && result.status === 0,
  };
}

export function identityListArguments() {
  return [...IDENTITY_LIST_ARGS];
}

export function codesignArguments(identityHash, targetPath) {
  return [...CODESIGN_BASE_ARGS, '-s', identityHash, targetPath];
}

export function codesignDisplayArguments(targetPath) {
  return [...CODESIGN_DISPLAY_ARGS, targetPath];
}

export function codesignVerifyArguments(targetPath) {
  return [...CODESIGN_VERIFY_ARGS, targetPath];
}

export function spctlAssessArguments(targetPath) {
  return [...SPCTL_ASSESS_ARGS, targetPath];
}

export function parseIdentityListing(output) {
  const identities = [];
  const invalidLines = [];
  for (const line of String(output ?? '').split(/\r?\n/u)) {
    const trimmed = line.trim();
    if (trimmed.length === 0 || /^\d+ valid identities found$/u.test(trimmed)) continue;
    const match = IDENTITY_LINE.exec(line);
    if (match) {
      identities.push({ hash: match[1], name: match[2].trim() });
      continue;
    }
    invalidLines.push(trimmed);
  }
  return { identities, invalidLines };
}

function matchOverride(identities, override) {
  const exact = identities.filter((identity) => identity.hash === override || identity.name === override);
  if (exact.length === 0) {
    return { id: 'override-identity', status: 'rejected', reason: `override does not match any valid codesigning identity: ${override}` };
  }
  if (exact.length > 1) {
    return { id: 'override-identity', status: 'rejected', reason: `override matches multiple codesigning identities: ${override}` };
  }
  return { id: 'override-identity', status: 'selected', identity: exact[0] };
}

function matchPreference(identities, preference) {
  const matches = identities.filter((identity) => preference.match(identity.name));
  if (matches.length === 0) {
    return { id: preference.id, status: 'unmatched', reason: `no valid codesigning identity matches ${preference.label}` };
  }
  if (matches.length > 1) {
    return {
      id: preference.id,
      status: 'ambiguous',
      reason: `multiple valid codesigning identities match ${preference.label}: ${matches.map((identity) => identity.name).join(', ')}`,
    };
  }
  return { id: preference.id, status: 'selected', identity: matches[0] };
}

// Pure decision core: first applicable rule decides; `selected` wins, every
// other terminal status fails closed (no downgrade to ad-hoc or weaker class).
export function selectCodesignIdentity({ identities = [], override = '' } = {}) {
  const input = { identities, override: String(override ?? '').trim() };
  const traces = [];
  for (const rule of SELECTION_RULES) {
    if (!rule.applies(input)) {
      traces.push({ id: rule.id, status: 'skipped' });
      continue;
    }
    const outcome = rule.source === 'override'
      ? matchOverride(input.identities, input.override)
      : matchPreference(input.identities, rule.preference);
    if (outcome.status === 'selected') {
      const signerClass = SIGNER_EXPECTATIONS.find((expectation) => expectation.matchesIdentityName(outcome.identity.name));
      if (!signerClass) {
        return {
          id: rule.id,
          status: 'rejected',
          reason: `override identity is not a supported Apple signing identity: ${outcome.identity.name}`,
        };
      }
      return outcome;
    }
    traces.push(outcome);
    if (rule.terminal) break;
  }
  return {
    id: 'no-keychain-identity',
    status: 'exhausted',
    reason: 'no valid codesigning identity is available on this keychain',
    traces,
  };
}

export function parseDisplayField(output, label) {
  const match = new RegExp(`^${label}=(.*)$`, 'mu').exec(String(output ?? ''));
  return match ? match[1].trim() : '';
}

export function parseDisplayFields(output) {
  const text = String(output ?? '');
  const authorities = text
    .split(/\r?\n/u)
    .filter((line) => line.startsWith('Authority='))
    .map((line) => line.slice('Authority='.length).trim());
  const teamIdentifier = parseDisplayField(text, 'TeamIdentifier');
  const signatureSize = parseDisplayField(text, 'Signature size');
  return {
    identifier: parseDisplayField(text, 'Identifier'),
    signatureSize,
    signed: /^\d+$/u.test(signatureSize) && Number(signatureSize) > 0,
    teamIdentifier,
    hasTeam: teamIdentifier.length > 0 && teamIdentifier !== ADHOC_TEAM_ID,
    authorities,
  };
}

// The keychain certificate of the selected identity is the only Team source:
// the identity listing prints a personal e-mail suffix, not the Team.
export function teamFromCertificate(pem) {
  const certificate = new X509Certificate(pem);
  const match = /(?:^|\n)OU=([A-Z0-9]{10})(?:\n|$)/u.exec(certificate.subject);
  return match ? match[1] : '';
}

// Apple Development certificates carry the developer EKU OID as a critical
// extension; `codesign -dvvv` never prints it, the certificate does.
export function certificateCarriesAppleDevelopmentOid(pem) {
  const der = new X509Certificate(pem).raw;
  return der.includes(encodeOid(APPLE_DEVELOPMENT_OID));
}

function base128(value) {
  const bytes = [value & 0x7f];
  let rest = value >>> 7;
  while (rest > 0) {
    bytes.unshift((rest & 0x7f) | 0x80);
    rest >>>= 7;
  }
  return bytes;
}

export function encodeOid(oid) {
  const arcs = String(oid).split('.').map((arc) => Number(arc));
  const body = [arcs[0] * 40 + arcs[1], ...arcs.slice(2).flatMap((arc) => base128(arc))];
  return Buffer.from([0x06, body.length, ...body]);
}

// Pure verifier core over already-captured tool evidence. `displayText` is the
// combined `codesign -dvvv` output (it writes to stderr). `spctl` output is
// recorded by the caller only; it never decides this verdict.
export function verifySignerEvidence({ identityName, certificatePem, display, verify }) {
  const name = String(identityName ?? '');
  const expectation = SIGNER_EXPECTATIONS.find((candidate) => candidate.matchesIdentityName(name));
  if (!expectation) {
    throw new Error(`unsupported codesigning identity class: ${identityName}`);
  }
  const team = teamFromCertificate(certificatePem);
  if (!TEAM_ID.test(team)) {
    throw new Error(`no keychain Team identifier for identity: ${identityName}`);
  }
  // `codesign -dvvv` prints its description to stderr; both streams are evidence.
  const displayText = `${display?.stdout ?? ''}\n${display?.stderr ?? ''}`;
  const fields = parseDisplayFields(displayText);
  const failures = [];
  if (display?.status !== 0) {
    failures.push(`codesign display exit ${display?.status}: ${String(display?.stderr ?? '').trim() || 'no stderr'}`);
  }
  if (!fields.signed) {
    failures.push('signed binary carries no signature');
  }
  if (!fields.hasTeam) {
    failures.push('signature is ad-hoc or has no Team identifier');
  } else if (fields.teamIdentifier !== team) {
    failures.push(`signer Team ${fields.teamIdentifier} does not match expected Team ${team}`);
  }
  if (!certificateCarriesAppleDevelopmentOid(certificatePem)) {
    failures.push(`keychain certificate misses the Apple Development OID ${APPLE_DEVELOPMENT_OID}`);
  }
  const [leaf] = fields.authorities;
  if (!leaf || !expectation.leafAuthority(leaf)) {
    failures.push(`leaf authority does not match ${expectation.leafLabel}: ${leaf ?? '<missing>'}`);
  }
  if (!fields.authorities.some((authority) => APPLE_INTERMEDIATE.test(authority))) {
    failures.push('certificate chain misses the Apple intermediate authority');
  }
  if (!fields.authorities.some((authority) => APPLE_ROOT.test(authority))) {
    failures.push('certificate chain does not terminate at an Apple root authority');
  }
  if (verify?.status !== 0) {
    failures.push(`codesign strict verify exit ${verify?.status}: ${String(verify?.stderr ?? '').trim() || 'no stderr'}`);
  }
  if (failures.length > 0) {
    throw new Error(`signature verification failed: ${failures.join('; ')}`);
  }
  return { identityClass: expectation.id, expectedTeam: team, fields };
}

export function listCodesignIdentities(run = spawnSync) {
  const result = commandResult('security', identityListArguments(), run);
  if (result.error) {
    throw new Error(`cannot list macOS codesigning identities: ${result.error}`);
  }
  if (!result.ok) {
    throw new Error(`cannot list macOS codesigning identities (security exit ${result.status}): ${result.stderr.trim() || 'no stderr'}`);
  }
  const parsed = parseIdentityListing(result.stdout);
  if (parsed.invalidLines.length > 0) {
    throw new Error(`unparsable codesigning identity listing: ${parsed.invalidLines.join(' | ')}`);
  }
  return parsed.identities;
}

// Fail-closed resolution for one process. Returns null only on non-darwin.
export function resolveCodesignIdentity({
  platform = process.platform,
  env = process.env,
  listIdentities = listCodesignIdentities,
} = {}) {
  if (platform !== 'darwin') return null;
  const decision = selectCodesignIdentity({
    identities: listIdentities(),
    override: env[IDENTITY_OVERRIDE_ENV] ?? '',
  });
  if (decision.status !== 'selected') {
    throw new Error(
      `no valid macOS codesigning identity: ${decision.reason} (set ${IDENTITY_OVERRIDE_ENV} to an exact keychain identity name or SHA-1)`,
    );
  }
  return decision.identity;
}

// Imperative shell: sign one target with an already-resolved keychain identity.
export function signExecutableWithIdentity(identity, targetPath, run = spawnSync) {
  const target = path.resolve(targetPath);
  const result = commandResult('codesign', codesignArguments(identity.hash, target), run);
  if (!result.ok) {
    throw new Error(
      `codesign failed for ${targetPath} with identity ${identity.name} (${identity.hash.slice(0, 8)}): ${result.error || result.stderr.trim() || `exit ${result.status}`}`,
    );
  }
}

// Pure parse of `security find-certificate -a -Z -p`: each PEM block is
// preceded by its SHA-256 / SHA-1 hash lines.
export function parseKeychainCertificates(output) {
  const certificates = [];
  let sha1 = '';
  let pem = null;
  for (const line of String(output ?? '').split(/\r?\n/u)) {
    const hash = /^SHA-1 hash: ([0-9A-F]{40})$/u.exec(line);
    if (hash) {
      sha1 = hash[1];
      continue;
    }
    if (line === '-----BEGIN CERTIFICATE-----') {
      pem = [line];
      continue;
    }
    if (pem) {
      pem.push(line);
      if (line === '-----END CERTIFICATE-----') {
        certificates.push({ sha1, pem: pem.join('\n') });
        pem = null;
        sha1 = '';
      }
    }
  }
  return certificates;
}

// Imperative shell: the keychain certificate selected by SHA-1, as PEM.
export function keychainCertificatePem(identityHash, run = spawnSync) {
  const result = commandResult('security', ['find-certificate', '-a', '-Z', '-p'], run);
  if (!result.ok) {
    throw new Error(`cannot read keychain certificate ${identityHash} (security exit ${result.status}): ${result.stderr.trim() || 'no stderr'}`);
  }
  const found = parseKeychainCertificates(result.stdout).filter((certificate) => certificate.sha1 === identityHash);
  if (found.length !== 1) {
    throw new Error(`keychain certificate ${identityHash} resolved to ${found.length} entries`);
  }
  return found[0].pem;
}

// Imperative shell: capture display/verify evidence and apply the pure verdict.
export function verifySignedExecutable({
  targetPath,
  identity,
  platform = process.platform,
  run = spawnSync,
}) {
  if (platform !== 'darwin') return null;
  const target = path.resolve(targetPath);
  const display = commandResult('codesign', codesignDisplayArguments(target), run);
  const verify = commandResult('codesign', codesignVerifyArguments(target), run);
  const certificatePem = keychainCertificatePem(identity.hash, run);
  const verdict = verifySignerEvidence({
    identityName: identity.name,
    certificatePem,
    display,
    verify,
  });
  return { targetPath: target, identity, ...verdict, display, verify };
}

// spctl is captured as honest evidence only; its verdict is not a gate.
export function assessWithSpctl({ targetPath, platform = process.platform, run = spawnSync }) {
  if (platform !== 'darwin') return null;
  return commandResult('spctl', spctlAssessArguments(path.resolve(targetPath)), run);
}

export function shellQuote(value) {
  return `'${String(value).replace(/'/gu, `'\\''`)}'`;
}

function writeEvidenceLine(stream, label, result) {
  stream.write(`[codesign-identity] ${label} command: ${result.command} ${result.args.join(' ')}\n`);
  if (result.stdout.length > 0) stream.write(result.stdout.endsWith('\n') ? result.stdout : `${result.stdout}\n`);
  if (result.stderr.length > 0) stream.write(result.stderr.endsWith('\n') ? result.stderr : `${result.stderr}\n`);
  stream.write(`[codesign-identity] ${label} exit code: ${result.status}\n`);
}

function cliIdentity(argv, env) {
  const identity = resolveCodesignIdentity({ env });
  if (!identity) {
    throw new Error('platform does not use codesigning');
  }
  return argv.includes('--hash') ? identity.hash : `${identity.hash} ${identity.name}`;
}

function cliSign(argv, env) {
  const index = argv.indexOf('--sign');
  const target = argv[index + 1];
  if (!target) throw new Error('--sign requires a target path');
  signExecutableWithIdentity(resolveCodesignIdentity({ env }), target);
  return `signed ${target}`;
}

function cliVerify(argv, env) {
  const index = argv.indexOf('--verify');
  const target = argv[index + 1];
  if (!target) throw new Error('--verify requires a target path');
  const identity = resolveCodesignIdentity({ env });
  const evidence = verifySignedExecutable({ targetPath: target, identity });
  writeEvidenceLine(process.stdout, 'codesign -dvvv', evidence.display);
  writeEvidenceLine(process.stdout, 'codesign --verify --strict --verbose=2', evidence.verify);
  writeEvidenceLine(process.stdout, 'spctl -a -vv -t exec (recorded, not a gate)', assessWithSpctl({ targetPath: target }));
  process.stdout.write(`[codesign-identity] verified ${target} as ${evidence.identityClass} with Team ${evidence.expectedTeam}\n`);  return '';
}

// Single entry used by install/copy/pack owners: no-op off darwin, fail-closed on darwin.
export function signExecutable(targetPath, { identity, platform = process.platform } = {}) {
  if (platform !== 'darwin') return;
  signExecutableWithIdentity(identity ?? resolveCodesignIdentity({ platform }), targetPath);
}

export const CLI_SUBCOMMANDS = [
  { flag: '--sign', run: cliSign },
  { flag: '--verify', run: cliVerify },
];

export const CLI_ACTIONS = [
  ...CLI_SUBCOMMANDS,
  { flag: null, run: cliIdentity },
];

function runCli(argv, env) {
  const action = CLI_ACTIONS.find((candidate) => candidate.flag === null || argv.includes(candidate.flag));
  const message = action.run(argv, env);
  if (message.length > 0) process.stdout.write(`${message}\n`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    runCli(process.argv.slice(2), process.env);
  } catch (error) {
    process.stderr.write(`[codesign-identity] ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 2;
  }
}
