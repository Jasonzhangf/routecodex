import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const workspace = fileURLToPath(new URL('../', import.meta.url));

function invoke(program, args, input) {
  const run = spawnSync(program, args, {
    cwd: workspace, input, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024,
  });
  if (run.error) throw run.error;
  if (run.status !== 0) throw new Error(run.stderr.trim() || `${program} failed`);
  return run.stdout;
}

// Ask Cargo once per process. Use its actual artifact even with a custom target directory.
let executable;
function buildConsumer() {
  const output = invoke('cargo', ['build', '--locked', '--manifest-path', 'ci/Cargo.toml',
    '--bin', 'routecodex-ci', '--message-format=json-render-diagnostics']);
  const artifacts = output.trim().split('\n').map(line => JSON.parse(line))
    .filter(row => row.reason === 'compiler-artifact' && row.target.name === 'routecodex-ci' && row.executable);
  if (artifacts.length !== 1) throw new Error('Expected one routecodex-ci executable');
  return artifacts[0].executable;
}

export function ciRequest(command, input) {
  executable ??= buildConsumer();
  return JSON.parse(invoke(executable, [command], JSON.stringify(input)));
}

export function caseRows(rows, idOf, requested) {
  const plan = ciRequest('cases', { ids: rows.map(idOf), requested });
  if (!Array.isArray(plan) || !plan.length || plan.length !== (requested == null ? rows.length : 1)
      || new Set(plan).size !== plan.length) throw new Error('incomplete or duplicate case plan');
  return plan.map(index => {
    if (!Number.isSafeInteger(index) || index < 0 || index >= rows.length) throw new Error('invalid case index');
    return rows[index];
  });
}
