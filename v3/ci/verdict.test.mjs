import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { parse } from 'yaml';
import { Evaluator, Lexer, Parser, data } from '@actions/expressions';
import { caseRows } from './consumer.mjs';
import { finalizeReport } from '../scripts/tests/protocol-live-mock/report-model.mjs';

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const { jobs } = parse(read('../../.github/workflows/test.yml'));
const manifest = JSON.parse(read('../fixtures/protocol-live-mock-matrix/manifest.json'));
const cli = fileURLToPath(new URL('./verdict.mjs', import.meta.url));
const defaults = {
  changed: 'true', v3_architecture: 'false', v3_provider: 'false', v3_session: 'false',
  v3_debug: 'false', v3_router: 'false', v3_tool: 'false', v3_rust: 'false',
  v3_dagpipe: 'false', v3_red_fixtures: 'false',
  v3: 'false', v3_build: 'false', v3_protocol_matrix: 'false', v3_lifecycle_install: 'false',
  full_ci: 'false', v3_test_args: '--workspace --exclude routecodex-v3-cli --exclude routecodex-v3-lifecycle',
  v3_test_run_host: 'false',
  v3_requirement_scripts: 'none',
};
const matrixOnly = { v3: 'true', v3_protocol_matrix: 'true', v3_test_run_host: 'true' };
const build = { v3: 'true', v3_build: 'true' };

function selected(condition, outputs, env = {}) {
  const expression = new Parser(new Lexer(condition).lex().tokens, ['needs', 'env'], []).parse();
  const context = JSON.parse(JSON.stringify({ needs: { scope: { outputs } }, env }), data.reviver);
  const result = new Evaluator(expression, context).evaluate();
  assert.equal(result.kind, data.Kind.Boolean, `workflow expression did not return boolean: ${condition}`);
  return result.value;
}

const scopeCases = [
  ['scope-matrix-entry', matrixOnly, true, true, true],
  ['scope-doc-only', {}, false, false, false],
  ['scope-doc-push', { v3_test_run_host: 'true' }, false, false, false],
  ['scope-fast-only', { v3: 'true' }, true, false, false],
  ['scope-build', build, true, true, false],
  ['scope-lifecycle', { v3: 'true', v3_lifecycle_install: 'true' }, true, true, false],
  ['scope-full-ci', { full_ci: 'true' }, true, true, true],
];
for (const [id, flags, fast, install, matrix] of caseRows(scopeCases, row => row[0])) {
  test(id, () => {
    const outputs = { ...defaults, ...flags };
    assert.equal(selected(jobs['v3-fast-gates'].if, outputs), fast, id);
    assert.equal(selected(jobs.test.if, outputs), install, id);
    for (const name of ['Allow unprivileged user namespaces for Codex sandbox',
      'Prepare pinned Codex consumer', 'Installed V3 protocol live-mock matrix']) {
      assert.equal(selected(jobs.test.steps.find(step => step.name === name).if, outputs), matrix, name);
    }
  });
}

const hostCases = [
  ['host-lifecycle-requirement', { ...build, v3_lifecycle_install: 'true' }, true],
  ['host-scoped', { ...build, v3_test_run_host: 'true' }, true],
  ['host-fast-only', build, false],
  ['host-matrix-only', matrixOnly, false],
  ['host-full', { full_ci: 'true' }, true],
];
for (const [id, flags, host] of caseRows(hostCases, row => row[0])) {
  test(id, () => {
    const outputs = { ...defaults, ...flags };
    const installed = selected(jobs.test.env.RUN_INSTALL_TESTS.slice(4, -3), outputs);
    for (const name of ['Cache native previous-release migration fixture', 'Run host tests after install']) {
      const step = jobs.test.steps.find(step => step.name === name);
      assert.equal(selected(step.if, outputs, { RUN_INSTALL_TESTS: String(installed) }), host, name);
    }
  });
}

const dependencyCases = [
  ['verdict-always', ['scope', 'repo-sanity', 'v3-fast-gates', 'test']],
];
for (const [id, dependencies] of caseRows(dependencyCases, row => row[0])) {
  test(id, () => {
    assert.deepEqual(jobs.summarize?.needs, dependencies);
    assert.equal(jobs.summarize.if, 'always()');
    const upload = jobs.test.steps.find(step => step.uses?.startsWith('actions/upload-artifact@'));
    assert.equal(upload.with['if-no-files-found'], 'error');
    const download = jobs.summarize.steps.find(step => step.uses?.startsWith('actions/download-artifact@'));
    assert.ok(download);
    const run = jobs.summarize.steps.find(step => step.run?.includes('v3/ci/verdict.mjs'));
    assert.equal(run.if, 'always()');
    assert.equal(run.env.CI_NEEDS, '${{ toJSON(needs) }}');
  });
}

const jobVerdictCases = [
  ['required-success', true, 'success', 'PASS'],
  ['required-skipped', true, 'skipped', 'FAIL'],
  ['required-unknown', true, 'unknown', 'FAIL'],
  ['required-missing', true, undefined, 'FAIL'],
  ['optional-skipped', false, 'skipped', 'SKIPPED_OUT_OF_SCOPE'],
  ['unexpected-failure', false, 'failure', 'FAIL'],
];
for (const [id, required, result, expected] of caseRows(jobVerdictCases, row => row[0])) {
  test(id, async () => {
    const { jobVerdict } = await import('./verdict.mjs');
    assert.equal(jobVerdict(required, result), expected);
  });
}

const passed = manifest.cases.map(case_id => ({ case_id, status: 'passed' }));
const first = passed[0].case_id;
const report = cases => finalizeReport({
  harness_id: manifest.harness_id, binary: { kind: 'installed' }, cleanup: { complete: true },
  status: 'baseline_complete', cases,
});
const complete = report(passed);
const docs = { 'v3-fast-gates': 'skipped', test: 'skipped' };
const capability = { case_id: first, status: 'not_run', classification: 'capability', diagnostic: 'consumer unavailable' };
const failed = { case_id: first, status: 'failed', diagnostic: 'wire mismatch' };
const verdictCases = [
  ['docs', {}, docs, null, 'PASS', 'SKIPPED_OUT_OF_SCOPE'],
  ['build-no-matrix', build, {}, null, 'PASS', 'v3_build'],
  ['host-only', { ...build, v3_test_run_host: 'true', v3_test_args: 'host-only' }, {}, null, 'PASS', 'v3_build'],
  ['host-and-cargo', { ...build, v3_test_run_host: 'true' }, {}, null, 'PASS', 'v3_build'],
  ['missing-with-host', { ...build, v3_test_run_host: 'true', v3_test_args: undefined }, {}, null, 'FAIL', 'v3_test_args'],
  ['host-disabled', { ...build, v3_test_args: 'host-only' }, {}, null, 'FAIL', 'v3_test_args'],
  ['missing-script-plan', { ...build, v3_requirement_scripts: undefined }, {}, null, 'FAIL', 'v3_requirement_scripts'],
  ['planned-script', { ...build, v3_requirement_scripts: 'verify:v3-stage-protocol-shapes' }, {}, null, 'PASS', 'verify:v3-stage-protocol-shapes'],
  ['cargo-unplanned', { ...build, v3_test_args: '' }, {}, null, 'FAIL', 'v3_test_args'],
  ['fast-failure', build, { 'v3-fast-gates': 'failure' }, null, 'FAIL', 'failure'],
  ['sanity-failure', build, { 'repo-sanity': 'failure' }, null, 'FAIL', 'failure'],
  ['scope-failure', build, { scope: 'failure' }, null, 'FAIL', 'failure'],
  ['scope-incomplete', { ...build, v3_protocol_matrix: undefined }, {}, null, 'FAIL', 'v3_protocol_matrix'],
  ['scope-host-missing', { ...build, v3_test_run_host: undefined }, {}, null, 'FAIL', 'v3_test_run_host'],
  ['scope-fast-incomplete', { ...build, v3_rust: undefined }, {}, null, 'FAIL', 'v3_rust'],
  ['scope-invalid', { ...build, full_ci: 'yes' }, {}, null, 'FAIL', 'full_ci'],
  ['cancelled', build, { test: 'cancelled' }, null, 'FAIL', 'cancelled'],
  ['missing-job', build, { test: undefined }, null, 'FAIL', 'test'],
  ['selected-skipped', matrixOnly, { test: 'skipped' }, complete, 'FAIL', 'skipped'],
  ['full-ci', { full_ci: 'true' }, {}, complete, 'PASS', 'full_ci'],
  ['full-fast-skipped', { full_ci: 'true' }, { 'v3-fast-gates': 'skipped' }, complete, 'FAIL', 'skipped'],
  ['matrix-complete', matrixOnly, {}, complete, 'PASS', 'v3_protocol_matrix'],
  ['missing-report', matrixOnly, {}, null, 'BLOCKED', 'ENOENT'],
  ['cancel-before-report', matrixOnly, { test: 'cancelled' }, null, 'FAIL', 'cancelled'],
  ['skipped-no-report', matrixOnly, { test: 'skipped' }, null, 'FAIL', 'skipped'],
  ['fast-failed-no-report', matrixOnly, { 'v3-fast-gates': 'failure' }, null, 'FAIL', 'failure'],
  ['invalid-json', matrixOnly, {}, '{', 'FAIL', 'JSON'],
  ['zero-hits', matrixOnly, {}, report([]), 'FAIL', first],
  ['missing-id', matrixOnly, {}, report(passed.slice(1)), 'FAIL', first],
  ['duplicate-replaces-id', matrixOnly, {}, report([...passed.slice(1), passed[1]]), 'FAIL', first],
  ['capability-skip', matrixOnly, {}, report([capability, ...passed.slice(1)]), 'BLOCKED', 'consumer unavailable'],
  ['ignored', matrixOnly, {}, report([{ case_id: first, status: 'ignored' }, ...passed.slice(1)]), 'FAIL', first],
  ['infra', matrixOnly, { test: 'failure' }, report([{ case_id: first, status: 'infra_failure',
    diagnostic: 'runner failed' }, ...passed.slice(1)]), 'BLOCKED', 'runner failed'],
  ['failed-retry', matrixOnly, {}, report([failed, ...passed]), 'FAIL', 'wire mismatch', ['failed', 'passed']],
  ['wrong-binary', matrixOnly, {}, { ...complete, binary: { kind: 'candidate' } }, 'FAIL', 'installed'],
  ['unexpected-case', matrixOnly, {}, report([...passed, { case_id: 'stale-id', status: 'passed' }]), 'FAIL', 'stale-id'],
  ['entry-gap', matrixOnly, {}, { ...complete, entries: complete.entries.slice(1) }, 'FAIL', first],
  ['case-gap', matrixOnly, {}, { ...complete, cases: complete.cases.slice(1) }, 'FAIL', first],
  ['cleanup-incomplete', matrixOnly, {}, { ...complete, cleanup: { complete: false } }, 'BLOCKED', 'cleanup'],
];
for (const [id, flags, results, evidence, expected, detail, attempts] of caseRows(verdictCases, row => row[0])) {
  test('cli-' + id, t => {
    const needs = { scope: { outputs: { ...defaults, ...flags }, result: 'success' } };
    for (const [job, result] of Object.entries({
      'repo-sanity': 'success', 'v3-fast-gates': 'success', test: 'success', ...results,
    })) needs[job] = { ...needs[job], result };
    const dir = mkdtempSync(join(tmpdir(), 'ci-verdict-'));
    try {
      const path = join(dir, 'baseline-report.json');
      if (evidence !== null) writeFileSync(path, typeof evidence === 'string' ? evidence : JSON.stringify(evidence));
      const run = spawnSync(process.execPath, [cli, path], {
        encoding: 'utf8', env: { ...process.env, CI_NEEDS: JSON.stringify(needs) },
      });
      assert.equal(run.status, expected === 'PASS' ? 0 : 1, run.stderr || run.stdout);
      assert.ok(run.stdout, run.stderr);
      const receipt = JSON.parse(run.stdout);
      t.diagnostic(`cli-${id} exit=${run.status} verdict=${receipt.verdict} gaps=${receipt.matrix?.gaps?.length ?? '-'}`);
      assert.equal(receipt.verdict, expected, run.stdout);
      assert.ok(run.stdout.includes(detail), run.stdout);
      if (expected !== 'PASS') assert.ok(receipt.recovery, run.stdout);
      if (attempts) assert.deepEqual(receipt.matrix.gaps[0].attempts.map(a => a.status), attempts);
    } finally {
      rmSync(dir, { recursive: true });
    }
  });
}
