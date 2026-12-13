import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { REPORT_SCHEMA_VERSION } from '../scripts/tests/protocol-live-mock/report-model.mjs';
import { ciRequest } from './consumer.mjs';

export function jobVerdict(required, result) {
  return ciRequest('job', { required, result });
}

function describe({ status, raw_status, classification, diagnostic, error, reason }) {
  return { status, raw_status, classification, diagnostic, error, reason };
}

function readMatrix(path) {
  try {
    const manifest = JSON.parse(readFileSync(new URL('../fixtures/protocol-live-mock-matrix/manifest.json', import.meta.url)));
    const report = JSON.parse(readFileSync(path));
    const ids = Array.isArray(manifest.cases) ? manifest.cases : [];
    const expected = new Set(ids);
    const cases = Array.isArray(report.cases) ? report.cases : [];
    const entries = Array.isArray(report.entries) ? report.entries : [];
    const unexpected = [...new Set([...cases, ...entries].map(row => row.case_id).filter(id => !expected.has(id)))];
    const groups = ids.map(case_id => {
      const rows = cases.filter(row => row.case_id === case_id);
      const attempts = entries.filter(row => row.case_id === case_id);
      return { case_id, cases: rows.map(describe), attempts: attempts.map(describe),
        duplicate_count: rows[0]?.duplicate_count };
    });
    return {
      ids, count: ids.length, unique: expected.size === ids.length,
      names: ids.every(id => typeof id === 'string' && id.trim()),
      cases: Array.isArray(report.cases), entries: Array.isArray(report.entries), unexpected, groups,
      harness: report.harness_id === manifest.harness_id, schema: report.report_schema_version === REPORT_SCHEMA_VERSION,
      binary: report.binary?.kind, halt: report.halt_reason, clean: Boolean(report.cleanup?.complete),
      complete: report.cleanup?.complete === true, status: report.status, statusMessage: 'Report status: ' + report.status,
    };
  } catch (error) {
    return { code: error.code, error: 'Matrix JSON: ' + error.message };
  }
}

function summarize(path) {
  const needs = JSON.parse(process.env.CI_NEEDS);
  const plan = ciRequest('verdict', { needs });
  if (plan.readMatrix) return ciRequest('verdict', { needs, matrix: readMatrix(path) });
  return plan;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const { receipt, exitCode } = summarize(process.argv[2]);
    if (typeof receipt?.verdict !== 'string' || ![0, 1].includes(exitCode)) {
      throw new Error('Invalid CI verdict receipt');
    }
    console.log(JSON.stringify(receipt));
    process.exitCode = exitCode;
  } catch (error) {
    console.log(JSON.stringify({ verdict: 'FAIL', error: error.message,
      recovery: 'Correct the reported plan, job or case failures and rerun the affected checks.' }));
    process.exitCode = 1;
  }
}
