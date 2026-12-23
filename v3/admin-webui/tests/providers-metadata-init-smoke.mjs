import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

// Exercise the production view initialization with a pending/rejected advisory
// metadata request. Inventory and navigation must not depend on that request.
const source = fs.readFileSync(new URL('../app/views/providers/index.js', import.meta.url), 'utf8')
  .replace(/^import .*;\n/gm, '');
for (const rejectMetadata of [false, true]) {
  const listeners = new Map();
  const calls = [];
  let settle;
  const metadata = new Promise((resolve, reject) => { settle = rejectMetadata ? reject : resolve; });
  const context = vm.createContext({
    document: { getElementById: (id) => ({ addEventListener: (event, callback) => listeners.set(`${id}:${event}`, callback) }) },
    handlers: {}, wireDrawer() {}, initShell() {},
    loadProbeMetadata: () => metadata,
    buildWizard: () => { calls.push('wizard'); return { open() {} }; },
    load: () => calls.push('inventory'), loadRoutes() {},
    startAutoRefresh: () => calls.push('refresh'),
    selectPatrolProvider: (id) => calls.push(id),
    loadPatrol() {}, renderPatrolProviderOptions() {}, openProbeFor() {}, runImport() {},
    showStatus: (_kind, message) => calls.push(message),
  });
  vm.runInContext(source, context);
  assert.ok(calls.includes('inventory'), 'pending metadata must not block inventory');
  assert.ok(calls.includes('refresh'), 'pending metadata must not block refresh');
  listeners.get('patrol-provider:change')({ target: { value: 'selected-provider' } });
  assert.ok(calls.includes('selected-provider'), 'Patrol navigation initializes before metadata');
  assert.ok(!calls.includes('wizard'), 'stage-dependent wizard waits for metadata');
  settle(rejectMetadata ? new Error('metadata unavailable') : {});
  await new Promise((resolve) => setImmediate(resolve));
  if (rejectMetadata) {
    assert.ok(calls.some((message) => message.includes('Provider metadata unavailable')));
    assert.ok(!calls.includes('wizard'));
  } else {
    assert.ok(calls.includes('wizard'));
  }
}
console.log('providers advisory metadata initialization PASS');
