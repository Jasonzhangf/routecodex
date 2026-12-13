import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { REPORT_SCHEMA_VERSION } from '../scripts/tests/protocol-live-mock/report-model.mjs';

const matrixFlags = ['v3_protocol_matrix', 'full_ci'];
const triggers = {
  scope: [],
  'repo-sanity': [],
  'v3-fast-gates': ['v3', 'full_ci'],
  test: ['v3_build', 'v3_lifecycle_install', ...matrixFlags],
};
const flags = [
  ...new Set(Object.values(triggers).flat()), 'changed', 'v3_architecture', 'v3_provider',
  'v3_session', 'v3_debug', 'v3_router', 'v3_tool', 'v3_rust', 'v3_dagpipe',
  'v3_red_fixtures', 'v3_test_run_host',
];
const recovery = {
  FAIL: 'Correct the reported plan, job or case failures and rerun the affected checks.',
  BLOCKED: 'Restore the missing runner capability or artifact and rerun the installed matrix.',
};

export function jobVerdict(required, result) {
  if (result === 'success') return 'PASS';
  if (!required && result === 'skipped') return 'SKIPPED_OUT_OF_SCOPE';
  return 'FAIL';
}

function describe({ status, raw_status, classification, diagnostic, error, reason }) {
  return { status, raw_status, classification, diagnostic, error, reason };
}

function matrixVerdict(manifest, report) {
  const ids = manifest.cases;
  if (!Array.isArray(ids) || !ids.length || new Set(ids).size !== ids.length ||
      ids.some(id => typeof id !== 'string' || !id.trim())) {
    return { verdict: 'FAIL', error: 'Invalid or empty manifest case list' };
  }
  const errors = [];
  if (!Array.isArray(report.cases) || !Array.isArray(report.entries)) {
    return { verdict: 'FAIL', error: 'Missing matrix cases or entries', missing: ids };
  }
  const expected = new Set(ids);
  const unexpected = [...new Set([...report.cases, ...report.entries]
    .map(row => row.case_id).filter(id => !expected.has(id)))];
  if (unexpected.length) errors.push({ unexpected });
  if (report.harness_id !== manifest.harness_id || report.report_schema_version !== REPORT_SCHEMA_VERSION ||
      report.binary?.kind !== 'installed') errors.push('Expected installed matrix report for this harness');
  if (report.halt_reason != null) errors.push(report.halt_reason);
  if (!report.cleanup?.complete) errors.push('Matrix cleanup incomplete');
  const gaps = [];
  let blocked = report.cleanup?.complete !== true || report.status === 'infra_failed';
  for (const case_id of ids) {
    const rows = report.cases.filter(row => row.case_id === case_id);
    const attempts = report.entries.filter(row => row.case_id === case_id);
    if (rows.length === 1 && rows[0].status === 'passed' && attempts.length > 0 &&
        attempts.every(row => row.status === 'passed') && rows[0].duplicate_count === attempts.length) continue;
    gaps.push({ case_id, cases: rows.map(describe), attempts: attempts.map(describe) });
    blocked ||= [...rows, ...attempts].some(row => row.status === 'infra_failure' ||
      (row.status === 'not_run' && row.classification === 'capability'));
  }
  if (report.status !== 'passed') errors.push('Report status: ' + report.status);
  return {
    verdict: blocked ? 'BLOCKED' : gaps.length || errors.length ? 'FAIL' : 'PASS',
    required: ids.length, passed: ids.length - gaps.length, gaps, errors,
  };
}

function readMatrix(path) {
  try {
    const manifest = JSON.parse(readFileSync(new URL('../fixtures/protocol-live-mock-matrix/manifest.json', import.meta.url)));
    return matrixVerdict(manifest, JSON.parse(readFileSync(path)));
  } catch (error) {
    return { verdict: error.code === 'ENOENT' ? 'BLOCKED' : 'FAIL', error: 'Matrix JSON: ' + error.message };
  }
}

function summarize(needs, path) {
  const outputs = needs?.scope?.outputs ?? {};
  const invalid = flags.filter(key => !['true', 'false'].includes(outputs[key]));
  // Both empty plans have explicit values. An omitted Actions output loses evidence.
  if (typeof outputs.v3_test_args !== 'string' || !outputs.v3_test_args.trim() ||
      (outputs.v3_test_args === 'host-only' && (outputs.v3_test_run_host !== 'true' || outputs.full_ci === 'true'))) {
    invalid.push('v3_test_args');
  }
  if (typeof outputs.v3_requirement_scripts !== 'string' || !outputs.v3_requirement_scripts.trim()) {
    invalid.push('v3_requirement_scripts');
  }
  const selected = keys => keys.filter(key => outputs[key] === 'true');
  const jobs = {};
  for (const [name, keys] of Object.entries(triggers)) {
    const result = needs?.[name]?.result ?? 'missing';
    const reasons = keys.length ? selected(keys) : ['always'];
    const required = reasons.length > 0 || invalid.length > 0 || needs?.scope?.result !== 'success';
    jobs[name] = { result, reasons, verdict: jobVerdict(required, result) };
  }
  const matrix = selected(matrixFlags).length ? readMatrix(path) : { verdict: 'SKIPPED_OUT_OF_SCOPE' };
  // An infrastructure failure in the matrix also fails its containing job.
  // Preserve independent job failures and cancellations even if the report is missing.
  const failed = Object.entries(jobs).some(([name, job]) => job.verdict === 'FAIL' &&
    !(name === 'test' && job.result === 'failure' && matrix.verdict === 'BLOCKED'));
  const verdict = invalid.length || failed || matrix.verdict === 'FAIL' ? 'FAIL'
    : matrix.verdict === 'BLOCKED' ? 'BLOCKED' : 'PASS';
  return { verdict, invalid, outputs, jobs, matrix, recovery: recovery[verdict] };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let receipt;
  try {
    receipt = summarize(JSON.parse(process.env.CI_NEEDS), process.argv[2]);
  } catch (error) {
    receipt = { verdict: 'FAIL', error: error.message, recovery: recovery.FAIL };
  }
  console.log(JSON.stringify(receipt));
  process.exitCode = receipt.verdict === 'PASS' ? 0 : 1;
}
