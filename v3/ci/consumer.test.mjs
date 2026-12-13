import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { caseRows } from './consumer.mjs';

const refused = [
  ['duplicate', ['a', 'b', 'b'], 'a', /TABLE_RULE_AMBIGUOUS/],
  ['missing', ['a', 'b'], 'c', /unknown case: c/],
];
for (const [name, ids, requested, expected] of caseRows(refused, row => row[0])) {
  test(`real case planner refuses ${name} before any execution`, () => {
    const executed = [];
    assert.throws(() => {
      for (const id of caseRows(ids, id => id, requested)) executed.push(id);
    }, expected);
    assert.deepEqual(executed, []);
  });
}

const failures = [
  ['unavailable', null, /ENOENT/],
  ['malformed', 'invalid', SyntaxError],
  ['incomplete', '[0]', /incomplete/],
  ['duplicate', '[1,1]', /duplicate/],
  ['out-of-range', '[0,2]', /invalid case index/],
];

// Obtain the real plan first, then break only the transport used by the nested request.
for (const [name, response, expected] of caseRows(failures, row => row[0])) {
  test(`case selection stops before execution on ${name} transport`, async () => {
    const { caseRows: isolatedRows } = await import(`./consumer.mjs?${name}`);
    const dir = mkdtempSync(join(tmpdir(), 'ci-consumer-'));
    const path = process.env.PATH;
    const ids = ['a', 'b'];
    try {
      if (response !== null) {
        const executable = join(dir, 'routecodex-ci');
        const artifact = { reason: 'compiler-artifact', target: { name: 'routecodex-ci' }, executable };
        writeFileSync(join(dir, 'cargo'), `#!/bin/sh\necho '${JSON.stringify(artifact)}'\n`, { mode: 0o700 });
        // Consume the request before replying so an early pipe close cannot mask the plan error.
        writeFileSync(executable, `#!/bin/sh\n/bin/cat > "$0.input" || exit 1\necho '${response}'\n`, { mode: 0o700 });
      }
      process.env.PATH = dir;
      const executed = [];
      assert.throws(() => {
        for (const row of isolatedRows(ids, id => id)) executed.push(row);
      }, expected);
      if (response !== null) {
        assert.deepEqual(JSON.parse(readFileSync(join(dir, 'routecodex-ci.input'), 'utf8')), { ids });
      }
      assert.deepEqual(executed, []);
    } finally {
      process.env.PATH = path;
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
