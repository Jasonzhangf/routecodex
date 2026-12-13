import assert from 'node:assert/strict';
import { test } from 'node:test';

import { caseRows } from '../../../ci/consumer.mjs';
import { matrixExitCode } from '../v3-protocol-live-mock-matrix.mjs';

function caseEntry(overrides = {}) {
  const entry = {
    case_id: 'case',
    status: 'passed',
    classification: 'pass',
    ...overrides,
  };
  return { raw_status: entry.status, ...entry };
}

function result(overrides = {}) {
  const base = {
    status: 'passed',
    summary: { total: 1, passed: 1, failed: 0, not_run: 0, infra_failure: 0 },
    cleanup: { complete: true },
    cases: [caseEntry()],
  };
  return {
    ...base,
    ...overrides,
    summary: { ...base.summary, ...(overrides.summary ?? {}) },
    cleanup: { ...base.cleanup, ...(overrides.cleanup ?? {}) },
    cases: overrides.cases ?? base.cases,
  };
}

const exitCases = [
  {
    id: 'passed',
    name: 'passed result exits 0 with or without capability-skip flag',
    report: result(),
    strict: 0,
    withCapabilitySkips: 0,
  },
  {
    id: 'passed-summary-zero',
    name: 'passed status with summary.passed=0 exits 1 in both modes',
    report: result({ status: 'passed', summary: { total: 1, passed: 0 } }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'summary-failed',
    name: 'summary.failed exits 1 even when capability skips are allowed',
    report: result({
      status: 'baseline_completed_with_failures',
      summary: { failed: 1 },
      cases: [caseEntry({ status: 'failed', classification: 'product' })],
    }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'summary-infra-failure',
    name: 'summary.infra_failure exits 1 even when capability skips are allowed',
    report: result({
      status: 'infra_failed',
      summary: { infra_failure: 1 },
      cases: [caseEntry({ status: 'infra_failure', classification: 'infrastructure' })],
    }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'summary-runner-failures',
    name: 'summary.runner_failures exits 1 even when capability skips are allowed',
    report: result({
      status: 'not_run',
      summary: { total: 2, passed: 1, not_run: 1, runner_failures: 1 },
      cases: [caseEntry(), caseEntry({ case_id: 'skip', status: 'not_run', classification: 'capability' })],
    }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'incomplete-cleanup',
    name: 'incomplete cleanup exits 1 even when capability skips are allowed',
    report: result({ cleanup: { complete: false } }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'capability-skip-allowed',
    name: 'flag allows capability-classified not_run when another case passed',
    report: result({
      status: 'not_run',
      summary: { total: 2, passed: 1, not_run: 1 },
      cases: [caseEntry(), caseEntry({ case_id: 'skip', status: 'not_run', classification: 'capability' })],
    }),
    strict: 1,
    withCapabilitySkips: 0,
  },
  {
    id: 'halted-not-run',
    name: 'flag still rejects halted not_run without capability classification',
    report: result({
      status: 'not_run',
      summary: { total: 2, passed: 1, not_run: 1 },
      cases: [caseEntry(), caseEntry({ case_id: 'halt', status: 'not_run', classification: null })],
    }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'no-passed-case',
    name: 'flag still rejects a result with no passed case',
    report: result({
      status: 'not_run',
      summary: { total: 1, passed: 0, not_run: 1 },
      cases: [caseEntry({ status: 'not_run', classification: 'capability' })],
    }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'halt-reason',
    name: 'non-null halt_reason exits 1 in strict and permissive modes',
    report: result({ halt_reason: 'owned resource cleanup incomplete' }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'unknown-raw-status',
    name: 'unknown raw status cannot be treated as a capability skip in either mode',
    report: result({
      status: 'not_run',
      summary: { total: 2, passed: 1, not_run: 1 },
      cases: [
        caseEntry(),
        caseEntry({ case_id: 'skip', status: 'not_run', raw_status: 'unknown_status', classification: 'capability' }),
      ],
    }),
    strict: 1,
    withCapabilitySkips: 1,
  },
  {
    id: 'duplicate-entry',
    name: 'duplicate entries cannot hide a non-capability raw entry in either mode',
    report: result({
      status: 'not_run',
      summary: { total: 2, entries: 3, passed: 1, not_run: 1, duplicate_entries: 1 },
      cases: [caseEntry(), caseEntry({ case_id: 'dup', status: 'not_run', classification: 'capability' })],
      entries: [
        caseEntry(),
        caseEntry({ case_id: 'dup', status: 'not_run', classification: 'capability' }),
        caseEntry({ case_id: 'dup', status: 'failed', classification: 'product' }),
      ],
    }),
    strict: 1,
    withCapabilitySkips: 1,
  },
];

for (const { name, report, strict, withCapabilitySkips } of caseRows(exitCases, row => row.id)) {
  test(name, () => {
    assert.equal(matrixExitCode(report), strict, 'strict mode');
    assert.equal(matrixExitCode(report, { allowCapabilitySkips: true }), withCapabilitySkips, 'allowCapabilitySkips');
  });
}
