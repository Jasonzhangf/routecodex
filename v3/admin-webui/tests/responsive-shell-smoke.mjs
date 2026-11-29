// Responsive shell, theme, Global Pulse, Reload guardrail & zero-overflow smoke test.
// Zero dependencies — runs with plain `node v3/admin-webui/tests/responsive-shell-smoke.mjs`.
import assert from "node:assert/strict";
import fs from "node:fs";
import { spawnSync } from "node:child_process";
import os from "node:os";
import path from "node:path";

function read(rel) {
  return fs.readFileSync(new URL(`../${rel}`, import.meta.url), "utf8");
}

function assertModuleParses(rel) {
  const tmp = path.join(os.tmpdir(), `rcc-ws4-smoke-${process.pid}-${path.basename(rel)}`);
  fs.writeFileSync(tmp, read(rel));
  const res = spawnSync(process.execPath, ["--check", tmp], { encoding: "utf8" });
  fs.rmSync(tmp, { force: true });
  assert.equal(res.status, 0, `${rel} must parse as ES module: ${res.stderr || res.stdout}`);
}

for (const mod of [
  "app/core.js",
  "app/charts.js",
  "app/shell.js",
  "app/drawer.js",
  "app/views/dashboard.js",
  "app/views/usage.js",
  "app/views/usage/index.js",
  "app/views/usage/context.js",
  "app/views/usage/state-filter.js",
  "app/views/usage/cooldown-view.js",
  "app/views/usage/stats-view.js",
  "app/views/usage/attempt-modal.js",
  "app/views/usage/requests-view.js",
  "app/views/providers.js",
  "app/views/providers/index.js",
  "app/views/providers/context.js",
  "app/views/providers/inventory.js",
  "app/views/providers/wizard.js",
  "app/views/providers/patrol.js",
  "app/views/providers/bulk-import.js",
]) {
  assertModuleParses(mod);
}

// 1. All 5 HTML pages: viewport meta, /styles.css, zero inline <style>
for (const page of ["index.html", "requests.html", "providers.html", "routes.html", "deploy.html"]) {
  const html = read(page);
  assert.match(html, /<meta name="viewport" content="width=device-width, initial-scale=1">/, `${page} viewport meta`);
  assert.match(html, /href="\/styles\.css"/, `${page} styles.css link`);
  assert.doesNotMatch(html, /<style[\s>]/i, `${page} must not contain inline <style>`);
  assert.doesNotMatch(html, /https?:\/\/[^\s"']*cdn/i, `${page} must have zero external CDN deps`);
}

// 2. Modular CSS entry & responsive 390x844 / 1440x900 contracts
const stylesEntry = read("styles.css");
for (const imp of [
  "/styles/tokens.css",
  "/styles/shell.css",
  "/styles/components.css",
  "/styles/views/usage.css",
  "/styles/views/routes.css",
  "/styles/views/providers.css",
  "/styles/views/deploy.css",
  "/styles/responsive-cards.css",
]) {
  assert.ok(stylesEntry.includes(imp), `styles.css must @import ${imp}`);
}

const tokensCss = read("styles/tokens.css");
assert.match(tokensCss, /\[data-theme="light"\]/, "tokens.css must define light theme");

const responsiveCss = read("styles/responsive-cards.css");
assert.match(responsiveCss, /@media \(max-width: 768px\)/, "responsive-cards.css must target <=768px");
assert.match(responsiveCss, /overflow-x:\s*hidden/, "mobile layout must prevent horizontal overflow");
assert.match(responsiveCss, /min-height:\s*44px/, "mobile touch targets must be >=44px");
assert.match(responsiveCss, /font-size:\s*16px/, "mobile inputs must be >=16px");
assert.match(responsiveCss, /\.mobile-tab-bar\s*\{/, "mobile 5-tab bottom bar must be styled");
assert.match(responsiveCss, /grid-template-columns:\s*repeat\(5,\s*minmax\(0,\s*1fr\)\)/, "mobile tab bar must have 5 columns");
assert.match(responsiveCss, /table\.responsive-table\s+tr/, "mobile card-stack table degradation must be defined");

// 3. Shell features: Global Pulse, Theme toggle, Cmd+K, Reload confirm guardrail, Mobile tabs
const shellJs = read("app/shell.js");
assert.match(shellJs, /global-pulse/, "shell.js must render Global Pulse");
assert.match(shellJs, /reload-confirm-dialog/, "shell.js must guard #reload-btn with confirmation dialog");
assert.match(shellJs, /cmdk-dialog/, "shell.js must provide Cmd+K quick jump dialog");
assert.match(shellJs, /mobile-tab-bar/, "shell.js must inject mobile bottom tab bar");
assert.match(shellJs, /applyTheme/, "shell.js must support dark/light theme toggle");

// 4. Dashboard & Usage Attempt Waterfall contracts
const dashHtml = read("index.html");
assert.match(dashHtml, /id="dashboard-cooldowns-panel"/, "index.html must expose #dashboard-cooldowns-panel");
const dashJs = read("app/views/dashboard.js");
assert.match(dashJs, /renderSparkline/, "dashboard.js must render SVG sparklines");
assert.match(dashJs, /reconcileKeyedList/, "dashboard.js must use keyed DOM updates");
assert.match(dashJs, /score_milli/, "dashboard.js must display score_milli");

const attemptModalJs = read("app/views/usage/attempt-modal.js");
assert.match(attemptModalJs, /renderDetailWaterfall/, "attempt-modal.js must render Attempt waterfall");
assert.match(attemptModalJs, /sample-copy-row/, "attempt-modal.js must provide sample path copy row");

// 5. Verify all relative ES imports/exports resolve and every view entry boots in ESM.
function walkJs(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walkJs(full));
    else if (entry.name.endsWith(".js")) out.push(full);
  }
  return out;
}
const appDir = path.resolve(new URL("../app", import.meta.url).pathname);
const jsFiles = walkJs(appDir);
const exportMap = new Map();
for (const file of jsFiles) {
  const src = fs.readFileSync(file, "utf8");
  const exported = new Set();
  for (const m of src.matchAll(/^\s*export\s+(?:async\s+)?(?:function\*?|const|let|var|class)\s+([A-Za-z_$][\w$]*)/gm)) {
    exported.add(m[1]);
  }
  for (const m of src.matchAll(/^\s*export\s*\{([^}]+)\}/gm)) {
    for (const part of m[1].split(",")) {
      const name = part.trim().split(/\s+as\s+/).pop().trim();
      if (name) exported.add(name);
    }
  }
  exportMap.set(file, exported);
}
for (const file of jsFiles) {
  const src = fs.readFileSync(file, "utf8");
  for (const m of src.matchAll(/import\s+(?:(\{[^}]*\})|[A-Za-z_$][\w$]*)\s+from\s+["']([^"']+)["']/gs)) {
    const target = path.resolve(path.dirname(file), m[2]);
    assert.ok(fs.existsSync(target), `${path.relative(appDir, file)} imports missing ${m[2]}`);
    if (m[1]) {
      const targetExports = exportMap.get(target) || new Set();
      for (const item of m[1].slice(1, -1).split(",")) {
        const name = item.trim().split(/\s+as\s+/)[0].trim();
        if (name) {
          assert.ok(targetExports.has(name), `${path.relative(appDir, file)} imports missing export '${name}' from ${m[2]}`);
        }
      }
    }
  }
}

function makeMockElement(tag = "div") {
  const listeners = new Map();
  return {
    tagName: tag.toUpperCase(),
    className: "",
    textContent: "",
    innerHTML: "",
    value: "all",
    checked: false,
    disabled: false,
    hidden: false,
    open: false,
    options: [],
    selectedIndex: 0,
    style: {},
    dataset: {},
    children: [],
    childNodes: [],
    classList: { add() {}, remove() {}, toggle() {}, contains() { return false; } },
    attributes: new Map(),
    setAttribute(k, v) { this.attributes.set(k, String(v)); },
    getAttribute(k) { return this.attributes.get(k) ?? null; },
    removeAttribute(k) { this.attributes.delete(k); },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const list = listeners.get(type);
      if (list) listeners.set(type, list.filter((item) => item !== fn));
    },
    append(...nodes) { this.children.push(...nodes); },
    appendChild(node) { this.children.push(node); return node; },
    replaceChildren(...nodes) { this.children = [...nodes]; },
    insertBefore(node) { return node; },
    remove() {},
    querySelector() { return makeMockElement(); },
    querySelectorAll() { return []; },
    closest() { return null; },
    contains() { return false; },
    showModal() { this.open = true; },
    close() { this.open = false; },
    focus() {},
    click() {
      for (const fn of listeners.get("click") || []) {
        fn({ preventDefault() {}, stopPropagation() {}, currentTarget: this, target: this });
      }
    },
    cloneNode() { return makeMockElement(tag); },
  };
}
const prevGlobals = {
  window: globalThis.window,
  document: globalThis.document,
  localStorage: globalThis.localStorage,
  fetch: globalThis.fetch,
  setInterval: globalThis.setInterval,
  clearInterval: globalThis.clearInterval,
  setTimeout: globalThis.setTimeout,
  clearTimeout: globalThis.clearTimeout,
};
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
const pendingTimers = new Set();
const mockById = new Map();
globalThis.setInterval = () => 0;
globalThis.clearInterval = () => {};
globalThis.setTimeout = (fn, ms, ...args) => {
  const id = realSetTimeout(() => {
    pendingTimers.delete(id);
    fn(...args);
  }, ms);
  pendingTimers.add(id);
  return id;
};
globalThis.clearTimeout = (id) => {
  pendingTimers.delete(id);
  realClearTimeout(id);
};
globalThis.window = {
  location: { pathname: "/", hash: "", search: "", href: "http://127.0.0.1:8777/" },
  addEventListener() {},
  removeEventListener() {},
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  innerWidth: 1440,
};
globalThis.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
globalThis.document = {
  documentElement: makeMockElement("html"),
  body: makeMockElement("body"),
  head: makeMockElement("head"),
  visibilityState: "visible",
  getElementById(id) {
    if (!mockById.has(id)) mockById.set(id, makeMockElement());
    return mockById.get(id);
  },
  querySelector: () => makeMockElement(),
  querySelectorAll: () => [],
  createElement: (tag) => makeMockElement(tag),
  createElementNS: (_ns, tag) => makeMockElement(tag),
  createTextNode: (t) => ({ nodeType: 3, textContent: t }),
  addEventListener() {},
  removeEventListener() {},
};
globalThis.fetch = async (url) => {
  const u = String(url);
  let body = {};
  if (u.includes("/api/admin/session")) body = { token: "test" };
  else if (u.includes("/api/overview")) body = { runtime: { managed_instance: { state: "running", instance_id: "test" }, ports: [] }, providers: { total: 1, enabled: 1, disabled: 0 }, traffic: { total_requests: 0, daily_requests: 0, persisted_provider_errors: 0, persisted_error_count: 0, cache_hit_rate_percent: 0, input_tokens: 0, output_tokens: 0, total_tokens: 0, route_targets: {} }, revisions: [], requests: {} };
  else if (u.includes("/api/environment")) body = { config: { path: "/tmp/c.toml", server_count: 0, provider_count: 0, routes: [] }, binary: { path: "/usr/local/bin/rccv3", version: "0.90.4953", sha256: "a".repeat(64) }, instance: { state: "running", instance_id: "test", pid: 1, pid_alive: true, errors: [], listeners: [] }, listeners: [], admin: { port: 8777 } };
  else if (u.includes("/api/observability/cooldown-pool")) body = { listeners: [] };
  else if (u.includes("/api/observability/records")) body = { records: [], total: 0, page: 1, page_size: 50, listener_ports: [], stats: { by_port: {} }, facets: {}, timeseries: [] };
  else if (u.includes("/api/observability/provider-usage")) body = { rows: [], summary: {}, range: {}, coverage: {} };
  else if (u.includes("/api/routes/active-keys")) body = { pools: [] };
  else if (u.includes("/api/routes")) body = { servers: [] };
  else if (u.includes("/api/providers/validate")) body = { ok: true, normalized_type: "openai_chat", base_url: "https://example.com/v1", default_model: "m", models: ["m"], errors: [] };
  else if (u.includes("/api/providers/discover")) body = { entries: [{ id: "m" }], models: ["m"] };
  else if (u.includes("/api/providers/routes/bind")) body = { use_ref: "p/m", already_bound: false, written: true };
  else if (u.includes("/api/providers/patrol/status")) body = { plan_count: 0, enabled_count: 0, next_tick_ms: 0, results_path: "" };
  else if (u.includes("/patrol/results")) body = { results: [] };
  else if (u.includes("/patrol")) body = { stored: false, plan: { enabled: false, interval_secs: 300, stages: [] } };
  else if (u.includes("/api/providers")) body = [];
  const raw = JSON.stringify(body);
  return { ok: true, status: 200, headers: { get: () => "application/json" }, json: async () => body, text: async () => raw };
};
for (const entry of ["views/dashboard.js", "views/usage/index.js", "views/providers/index.js", "views/routes.js", "views/deploy.js"]) {
  mockById.clear();
  await import(new URL(`../app/${entry}`, import.meta.url).href);
  await new Promise((resolve) => setTimeout(resolve, 25));
  if (entry === "views/providers/index.js") {
    const wizardPanel = globalThis.document.getElementById("wizard-panel");
    wizardPanel.hidden = true;
    globalThis.document.getElementById("add-provider-btn").click();
    assert.equal(wizardPanel.hidden, false, "clicking Add Provider must open the onboarding wizard");
    assert.ok(globalThis.document.getElementById("wizard-actions").children.length > 0, "first wizard step must render action buttons");
    assert.ok(globalThis.document.getElementById("wizard-body").children.length > 0, "first wizard step must render body");
    assert.ok(globalThis.document.getElementById("wizard-body").children[0].children.length > 0, "first wizard step must render step fields");
    // Walk through wizard steps (discover, validate, probe, commit, route) and execute Validate candidate
    const { buildWizard } = await import(new URL("../app/views/providers/wizard.js", import.meta.url).href);
    const wizard = buildWizard();
    wizard.open();
    wizard.form.reset({ provider_id: "smoke-provider", provider_type: "openai_chat", base_url: "https://example.com/v1", api_key: "fixture", default_model: "m" });
    wizard.go(2);
    const stepNodes = globalThis.document.getElementById("wizard-body").children.at(-1).children;
    const validateBtn = stepNodes.find((n) => n.textContent === "Validate candidate");
    assert.ok(validateBtn, "validate step must render Validate candidate button");
    validateBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    const resultRows = stepNodes.at(-1).children.map((n) => n.textContent);
    assert.ok(!resultRows.some((t) => String(t).includes("not defined")), `validate step failed: ${JSON.stringify(resultRows)}`);
    assert.ok(resultRows.length > 0, "validate step must render resultRow entries");
    wizard.go(3);
    wizard.go(4);
    wizard.go(5);
  }
}
for (const id of pendingTimers) realClearTimeout(id);
pendingTimers.clear();
Object.assign(globalThis, prevGlobals);

console.log("responsive shell and WS-4 modularization smoke passed");
