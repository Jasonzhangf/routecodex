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

function matchesMockSelector(node, selector) {
  if (!node || typeof node !== "object" || !node.tagName) return false;
  if (selector === "input:checked") return node.tagName === "INPUT" && Boolean(node.checked);
  if (selector.startsWith(".")) {
    return String(node.className || "").split(/\s+/).includes(selector.slice(1));
  }
  return node.tagName === selector.toUpperCase();
}

function collectMockText(node, out = []) {
  if (!node || typeof node !== "object") return out;
  if (node.textContent) out.push(String(node.textContent));
  for (const child of node.children || []) collectMockText(child, out);
  return out;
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
    style: { setProperty() {} },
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
    appendChild(node) {
      this.children.push(node);
      if (this.tagName === "SELECT" && node?.tagName === "OPTION" && this.children.length === 1) {
        this.value = node.value;
      }
      return node;
    },
    replaceChildren(...nodes) { this.children = [...nodes]; },
    insertBefore(node, ref) {
      const existingIdx = this.children.indexOf(node);
      if (existingIdx >= 0) this.children.splice(existingIdx, 1);
      const refIdx = ref ? this.children.indexOf(ref) : -1;
      if (refIdx >= 0) this.children.splice(refIdx, 0, node);
      else this.children.push(node);
      return node;
    },
    remove() {},
    querySelectorAll(selector) {
      const matched = [];
      const visit = (nodes) => {
        for (const child of nodes || []) {
          if (matchesMockSelector(child, selector)) matched.push(child);
          if (child?.children?.length) visit(child.children);
        }
      };
      visit(this.children);
      return matched;
    },
    querySelector(selector) {
      return this.querySelectorAll(selector)[0] || makeMockElement();
    },
    closest() { return null; },
    contains() { return false; },
    showModal() { this.open = true; },
    close() { this.open = false; },
    focus() {},
    click() {
      this.dispatchEvent({ type: "click" });
    },
    dispatchEvent(event = {}) {
      const type = String(event.type || "");
      for (const fn of listeners.get(type) || []) {
        fn({ preventDefault() {}, stopPropagation() {}, currentTarget: this, target: this, ...event });
      }
      return true;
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
const registeredIntervals = [];
const mockById = new Map();
globalThis.setInterval = (fn) => {
  registeredIntervals.push(fn);
  return registeredIntervals.length;
};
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
let activeKeysBody = {
  pools: [
    {
      server_id: "alpha",
      routing_group_id: "shared",
      pool_id: "default",
      health: [{
        server_id: "wrong-server",
        routing_group_id: "wrong-group",
        pool_id: "wrong-pool",
        provider_id: "p1",
        auth_alias: "k1",
        model_id: "m1",
        eligible: true,
        score_milli: 75,
      }],
    },
    {
      server_id: "beta",
      routing_group_id: "shared",
      pool_id: "default",
      health: [{ provider_id: "p2", auth_alias: "k2", model_id: "m2", eligible: true, score_milli: null }],
    },
  ],
};
let overviewBody = {
  runtime: {
    managed_instance: { state: "running", instance_id: "test" },
    ports: [{ server_id: "alpha", port: 4444, healthy: true, http_status: 200, endpoints: ["/v1/responses"] }],
  },
  providers: { total: 1, enabled: 1, disabled: 0 },
  traffic: {
    total_requests: 10,
    daily_requests: 10,
    persisted_provider_errors: 0,
    persisted_error_count: 0,
    cache_hit_rate_percent: 0,
    input_tokens: 0,
    output_tokens: 0,
    total_tokens: 0,
    route_targets: {},
  },
  revisions: [],
  requests: {},
};
let environmentBody = {
  config: { path: "/tmp/c.toml", server_count: 1, provider_count: 1, routes: [] },
  binary: { path: "/usr/local/bin/rccv3", version: "0.90.4953", sha256: "a".repeat(64) },
  instance: { state: "running", instance_id: "test", pid: 1, pid_alive: true, errors: [], listeners: [] },
  listeners: [{ server_id: "alpha", port: 4444, reachable: true, healthy: true, build_version: "v1" }],
  admin: { port: 8777 },
};
let cooldownPoolBody = { listeners: [] };
let activeKeysResponseOverride = null;
const fetchUrls = [];
globalThis.fetch = async (url) => {
  const u = String(url);
  fetchUrls.push(u);
  if (activeKeysResponseOverride && u.includes("/api/routes/active-keys")) {
    return activeKeysResponseOverride(u);
  }
  if (u.includes("/api/providers/probe/metadata")) {
    const metadata = {
      stages: [
        { id: "l1_contract", label: "L1 contract (offline candidate validation)", default_selected: true },
        { id: "l2_reachability_auth", label: "L2 reachability + auth", default_selected: true },
        { id: "l3_semantic", label: "L3 runtime HTTP 2xx", default_selected: true },
      ],
    };
    return {
      ok: true,
      status: 200,
      headers: { get: () => "application/json" },
      json: async () => metadata,
      text: async () => JSON.stringify(metadata),
    };
  }
  if (u.includes("/api/providers/probe")) {
    const encoder = new TextEncoder();
    const chunks = [
      encoder.encode('data: {"event":"stage_started","stage":"auth","label":"Auth","index":1,"total":1}\n\n'),
      encoder.encode('data: {"event":"stage_result","stage":"auth","label":"Auth","duration_ms":12}\n\n'),
      encoder.encode('data: {"event":"probe_complete","ok":true,"duration_ms":12,"probe_id":"p1"}\n\n'),
    ];
    let idx = 0;
    return {
      ok: true,
      status: 200,
      headers: { get: () => "text/event-stream" },
      body: {
        getReader() {
          return {
            async read() {
              if (idx < chunks.length) return { value: chunks[idx++], done: false };
              return { value: undefined, done: true };
            },
          };
        },
      },
    };
  }
  let body = {};
  if (u.includes("/api/admin/session")) body = { token: "test" };
  else if (u.includes("/api/overview")) body = overviewBody;
  else if (u.includes("/api/environment")) body = environmentBody;
  else if (u.includes("/api/observability/cooldown-pool")) body = cooldownPoolBody;
  else if (u.includes("/api/observability/records")) {
    body = {
      records: [],
      total: 0,
      page: 1,
      page_size: 50,
      listener_ports: [],
      stats: { by_port: {} },
      facets: {},
      provider_usage: {
        by_provider: [],
        summary: { total_requests: 3 },
        timeseries: [
          {
            date: "2026-11-29T05:00",
            request_count: 3,
            reported_total_tokens: 120,
            effective_input_tokens: 80,
            cache_read_tokens: 20,
          },
        ],
      },
      timeseries: [],
    };
  }
  else if (u.includes("/api/observability/provider-usage")) body = { rows: [], summary: {}, range: {}, coverage: {} };
  else if (u.includes("/api/routes/active-keys")) body = activeKeysBody;
  else if (u.includes("/api/routes")) body = { servers: [] };
  else if (u.includes("/api/providers/validate")) body = { ok: true, normalized_type: "openai_chat", base_url: "https://example.com/v1", default_model: "m", models: ["m"], errors: [] };
  else if (u.includes("/api/providers/discover")) body = { entries: [{ id: "m" }], models: ["m"] };
  else if (u.includes("/api/providers/routes/bind")) body = { use_ref: "p/m", already_bound: false, written: true };
  else if (u.includes("/api/providers/smoke-provider")) body = { provider_id: "smoke-provider", created: false, normalized_type: "openai_chat", path: "/tmp/provider.toml", backup: "/tmp/provider.bak", source_sha256: "abc", revision_seq: 2 };
  else if (u.includes("/api/providers/patrol/status")) body = { plan_count: 1, enabled_count: 1, next_tick_ms: 0, results_path: "" };
  else if (u.includes("/patrol/results")) body = { results: [] };
  else if (u.includes("/patrol")) body = {
    stored: false,
    plan: { enabled: false, interval_secs: 300, stages: ["l1_contract"] },
    patrol_metadata: {
      min_tick_ms: 1000,
      max_tick_ms: 30000,
      idle_tick_ms: 15000,
      default_interval_secs: 300,
      min_interval_secs: 30,
      max_interval_secs: 86400,
      default_result_limit: 50,
      max_result_limit: 500,
    },
    probe_metadata: {
      stages: [
        { id: "l1_contract", label: "L1 contract (offline candidate validation)", default_selected: true },
        { id: "l2_reachability_auth", label: "L2 reachability + auth", default_selected: true },
        { id: "l3_semantic", label: "L3 runtime HTTP 2xx", default_selected: true },
      ],
    },
  };
  else if (u.includes("/api/providers")) body = [{ id: "patrol-provider", provider_type: "openai_chat", base_url: "https://example.com/v1", models_count: 1, health: { ok: true, latency_ms: 12 } }];
  const raw = JSON.stringify(body);
  return { ok: true, status: 200, headers: { get: () => "application/json" }, json: async () => body, text: async () => raw };
};
for (const entry of ["views/dashboard.js", "views/usage/index.js", "views/providers/index.js", "views/routes.js", "views/deploy.js"]) {
  mockById.clear();
  fetchUrls.length = 0;
  registeredIntervals.length = 0;
  let releaseInitialActiveKeys = null;
  if (entry === "views/dashboard.js") {
    activeKeysResponseOverride = () => new Promise((resolve) => {
      releaseInitialActiveKeys = () => resolve({
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        text: async () => JSON.stringify(activeKeysBody),
      });
    });
  }
  await import(new URL(`../app/${entry}`, import.meta.url).href);
  await new Promise((resolve) => setTimeout(resolve, 25));
  if (entry === "views/dashboard.js") {
    const cooldownPanel = globalThis.document.getElementById("dashboard-cooldowns-panel");
    const summaryCards = globalThis.document.getElementById("summary-cards");
    assert.ok(summaryCards.children.length > 0, "overview #summary-cards must render immediately while /api/routes/active-keys stalls");
    const initialLoadingText = collectMockText(cooldownPanel).join("\n");
    assert.ok(initialLoadingText.includes("Loading active-key queue state"), `initial stalled dashboard must show loading state instead of empty: ${initialLoadingText}`);
    assert.ok(!initialLoadingText.includes("No active cooldowns or degraded active-key members reported."), "initial stalled dashboard must not falsely report empty");

    // Two startAutoRefresh ticks must still fire and render fresh overview, environment, and cooldown pool while /api/routes/active-keys stays pending.
    assert.ok(registeredIntervals.length >= 1, "dashboard must register startAutoRefresh interval");
    const autoRefreshTick = registeredIntervals.at(-1);
    const portsPanel = globalThis.document.getElementById("ports-panel");
    overviewBody = {
      ...overviewBody,
      traffic: { ...overviewBody.traffic, total_requests: 42, daily_requests: 42 },
    };
    environmentBody = {
      ...environmentBody,
      listeners: [{ server_id: "alpha", port: 4444, reachable: true, healthy: true, build_version: "v2" }],
    };
    cooldownPoolBody = {
      listeners: [{
        port: 4444,
        entries: [{ provider_id: "cool-p", auth_alias: "cool-k", model_id: "cool-m", kind: "cooldown", remaining_ms: 15000, score_milli: 60 }],
      }],
    };
    fetchUrls.length = 0;
    await autoRefreshTick();
    await new Promise((resolve) => setTimeout(resolve, 15));
    const tick1OverviewCount = fetchUrls.filter((u) => u.includes("/api/overview")).length;
    const tick1EnvCount = fetchUrls.filter((u) => u.includes("/api/environment")).length;
    const tick1CooldownCount = fetchUrls.filter((u) => u.includes("/api/observability/cooldown-pool")).length;
    assert.ok(tick1OverviewCount >= 1, `tick 1 must fetch /api/overview while active-keys stalls: got ${tick1OverviewCount}`);
    assert.equal(tick1EnvCount, 1, `tick 1 must fetch /api/environment while active-keys stalls: got ${tick1EnvCount}`);
    assert.ok(tick1CooldownCount >= 1, `tick 1 must fetch /api/observability/cooldown-pool while active-keys stalls: got ${tick1CooldownCount}`);
    const tick1SummaryText = collectMockText(summaryCards).join("\n");
    const tick1PortsText = collectMockText(portsPanel).join("\n");
    const tick1Text = collectMockText(cooldownPanel).join("\n");
    assert.ok(tick1SummaryText.includes("42"), `tick 1 must render updated overview total=42: ${tick1SummaryText}`);
    assert.ok(tick1PortsText.includes("build v2"), `tick 1 must render updated environment build v2: ${tick1PortsText}`);
    assert.ok(tick1Text.includes("cool-p / cool-k (cool-m)"), `tick 1 must render fresh cooldowns while active-keys stalls: ${tick1Text}`);
    assert.ok(tick1Text.includes("Loading active-key queue state"), `tick 1 must still keep active-keys loading notice: ${tick1Text}`);

    cooldownPoolBody = {
      listeners: [{
        port: 4444,
        entries: [{ provider_id: "cool-p2", auth_alias: "cool-k2", model_id: "cool-m2", kind: "cooldown", remaining_ms: 9000, score_milli: 45 }],
      }],
    };
    overviewBody = {
      ...overviewBody,
      traffic: { ...overviewBody.traffic, total_requests: 99, daily_requests: 99 },
    };
    environmentBody = {
      ...environmentBody,
      listeners: [{ server_id: "alpha", port: 4444, reachable: true, healthy: true, build_version: "v3" }],
    };
    fetchUrls.length = 0;
    await autoRefreshTick();
    await new Promise((resolve) => setTimeout(resolve, 15));
    assert.ok(fetchUrls.filter((u) => u.includes("/api/overview")).length >= 1, "tick 2 must continue fetching /api/overview while active-keys stalls");
    assert.equal(fetchUrls.filter((u) => u.includes("/api/environment")).length, 1, "tick 2 must continue fetching /api/environment while active-keys stalls");
    assert.ok(fetchUrls.filter((u) => u.includes("/api/observability/cooldown-pool")).length >= 1, "tick 2 must continue fetching /api/observability/cooldown-pool while active-keys stalls");
    assert.equal(fetchUrls.filter((u) => u.includes("/api/routes/active-keys")).length, 0, "stalled in-flight active-keys must not duplicate on ticks");
    const tick2SummaryText = collectMockText(summaryCards).join("\n");
    const tick2PortsText = collectMockText(portsPanel).join("\n");
    const tick2CooldownText = collectMockText(cooldownPanel).join("\n");
    assert.ok(tick2SummaryText.includes("99"), `tick 2 must render updated overview total=99: ${tick2SummaryText}`);
    assert.ok(tick2PortsText.includes("build v3"), `tick 2 must render updated environment build v3: ${tick2PortsText}`);
    assert.ok(tick2CooldownText.includes("cool-p2 / cool-k2 (cool-m2)"), `tick 2 must render updated cooldowns while active-keys stalls: ${tick2CooldownText}`);
    assert.ok(tick2CooldownText.includes("Loading active-key queue state"), `tick 2 must preserve active-keys loading notice: ${tick2CooldownText}`);

    cooldownPoolBody = { listeners: [] };
    activeKeysResponseOverride = null;
    releaseInitialActiveKeys();
    await new Promise((resolve) => setTimeout(resolve, 25));

    const panelText = collectMockText(cooldownPanel).join("\n");
    assert.ok(panelText.includes("alpha / shared / default"), `dashboard must qualify alpha listener/pool: ${panelText}`);
    assert.ok(!panelText.includes("wrong-server") && !panelText.includes("wrong-group") && !panelText.includes("wrong-pool"), `item-level IDs must not overwrite authoritative pool IDs: ${panelText}`);
    assert.ok(panelText.includes("beta / shared / default"), `dashboard must qualify beta listener/pool: ${panelText}`);
    assert.ok(panelText.includes("75"), `dashboard must render score_milli=75: ${panelText}`);
    assert.ok(panelText.includes("score n/a"), `dashboard must render 'score n/a' when score_milli is null: ${panelText}`);
    assert.ok(panelText.includes("Score unavailable for 1 active-key member(s)."), `dashboard must surface unavailable notice: ${panelText}`);
    assert.ok(!panelText.includes("All providers and keys are healthy"), "dashboard must not claim healthy when score_milli is unavailable");

    activeKeysBody = {
      pools: [
        {
          server_id: "broken",
          routing_group_id: { toString: null },
          pool_id: { toString: null },
          health: [{ provider_id: "p_bad", auth_alias: { toString: null }, model_id: "m_bad", eligible: false, score_milli: { toString: null } }],
        },
        {
          server_id: "alpha",
          routing_group_id: "shared",
          pool_id: "default",
          health: [{ provider_id: "p1", auth_alias: "k1", model_id: "m1", eligible: true, score_milli: 75 }],
        },
      ],
      errors: [],
    };
    globalThis.document.getElementById("refresh-btn").click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    const malformedMixText = collectMockText(cooldownPanel).join("\n");
    assert.ok(malformedMixText.includes("alpha / shared / default"), `valid pool must still render alongside malformed pool: ${malformedMixText}`);
    assert.ok(malformedMixText.includes("p_bad"), `malformed non-string fields must degrade without throwing: ${malformedMixText}`);

    activeKeysBody = { pools: [], errors: [] };
    globalThis.document.getElementById("refresh-btn").click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    const emptyText = collectMockText(cooldownPanel).join("\n");
    assert.ok(emptyText.includes("No active cooldowns or degraded active-key members reported."), `empty dashboard must not fabricate scores: ${emptyText}`);
    assert.ok(!emptyText.includes("100/150"), `empty dashboard must not fabricate score_milli 100/150: ${emptyText}`);

    // Stale 503 active-keys response from an earlier refresh must not overwrite a newer 200 refresh.
    let releaseStaleError;
    let callCount = 0;
    activeKeysResponseOverride = () => {
      callCount += 1;
      if (callCount === 1) {
        return new Promise((resolve) => {
          releaseStaleError = () => resolve({
            ok: false,
            status: 503,
            statusText: "Service Unavailable",
            headers: { get: () => "text/plain" },
            text: async () => "stale listener outage",
          });
        });
      }
      return Promise.resolve({
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        text: async () => JSON.stringify({
          pools: [{
            server_id: "fresh",
            routing_group_id: "rg",
            pool_id: "default",
            health: [{ provider_id: "p_fresh", auth_alias: "k1", model_id: "m1", eligible: true, score_milli: 80 }],
          }],
        }),
      });
    };
    const refreshBtn = globalThis.document.getElementById("refresh-btn");
    refreshBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 5));
    refreshBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 15));
    releaseStaleError();
    await new Promise((resolve) => setTimeout(resolve, 25));
    activeKeysResponseOverride = null;
    const raceText = collectMockText(cooldownPanel).join("\n");
    assert.ok(raceText.includes("fresh / rg / default"), `newer refresh pools must remain rendered: ${raceText}`);
    assert.ok(!raceText.includes("stale listener outage"), `older refresh 503 error must not leak into newer refresh: ${raceText}`);

    // A stalled active-keys endpoint must not delay rendering overview summary cards.
    let releaseStalledActiveKeys;
    activeKeysResponseOverride = () => new Promise((resolve) => {
      releaseStalledActiveKeys = () => resolve({
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        text: async () => JSON.stringify({ pools: [], errors: [] }),
      });
    });
    summaryCards.replaceChildren();
    refreshBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    assert.ok(summaryCards.children.length > 0, "overview #summary-cards must render immediately even while /api/routes/active-keys stalls");
    releaseStalledActiveKeys();
    await new Promise((resolve) => setTimeout(resolve, 25));
    activeKeysResponseOverride = null;
  }
  if (entry === "views/usage/index.js") {
    fetchUrls.length = 0;
    const grainEl = globalThis.document.getElementById("chart-grain");
    grainEl.value = "day";
    grainEl.dispatchEvent({ type: "change" });
    await new Promise((resolve) => setTimeout(resolve, 25));
    assert.ok(
      fetchUrls.some((u) => u.includes("/api/observability/records") && u.includes("grain=day")),
      `#chart-grain change must trigger loadStatistics (/api/observability/records?...&grain=day): ${JSON.stringify(fetchUrls)}`,
    );
    const usageChart = globalThis.document.getElementById("usage-chart");
    usageChart.replaceChildren();
    const metricEl = globalThis.document.getElementById("chart-metric");
    metricEl.value = "total_tokens";
    metricEl.dispatchEvent({ type: "change" });
    assert.ok(usageChart.children.length > 0, "#chart-metric change must invoke renderTimeseries and render #usage-chart");
  }
  if (entry === "views/providers/index.js") {
    const providersPanel = globalThis.document.getElementById("providers-panel");
    const patrolActionBtn = providersPanel.querySelectorAll("button").find((b) => b.textContent === "Patrol");
    assert.ok(patrolActionBtn, "providers inventory row must render Patrol action button");
    const patrolPanel = globalThis.document.getElementById("patrol-panel");
    patrolPanel.hidden = true;
    patrolActionBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    assert.equal(patrolPanel.hidden, false, "clicking inventory Patrol button must open #patrol-panel via handlers.selectPatrolProvider");
    const patrolPlanText = collectMockText(globalThis.document.getElementById("patrol-plan")).join(" ");
    assert.ok(patrolPlanText.includes("patrol-provider"), `patrol panel must load selected provider plan: ${patrolPlanText}`);

    const wizardPanel = globalThis.document.getElementById("wizard-panel");
    wizardPanel.hidden = true;
    globalThis.document.getElementById("add-provider-btn").click();
    assert.equal(wizardPanel.hidden, false, "clicking Add Provider must open the onboarding wizard");
    assert.ok(globalThis.document.getElementById("wizard-actions").children.length > 0, "first wizard step must render action buttons");
    assert.ok(globalThis.document.getElementById("wizard-body").children.length > 0, "first wizard step must render body");
    assert.ok(globalThis.document.getElementById("wizard-body").children[0].children.length > 0, "first wizard step must render step fields");
    // Walk through wizard steps (discover, validate, probe, commit, route) and execute handlers
    const { buildWizard } = await import(new URL("../app/views/providers/wizard.js", import.meta.url).href);
    const { state: providerState } = await import(new URL("../app/views/providers/context.js", import.meta.url).href);
    const wizard = buildWizard();
    wizard.open();
    wizard.form.reset({ provider_id: "smoke-provider", provider_type: "openai_chat", base_url: "https://example.com/v1", api_key: "fixture", default_model: "m" });
    wizard.go(2);
    const validateNodes = globalThis.document.getElementById("wizard-body").children.at(-1).children;
    const validateBtn = validateNodes.find((n) => n.textContent === "Validate candidate");
    assert.ok(validateBtn, "validate step must render Validate candidate button");
    validateBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    const validateRows = validateNodes.at(-1).children.map((n) => n.textContent);
    assert.ok(!validateRows.some((t) => String(t).includes("not defined")), `validate step failed: ${JSON.stringify(validateRows)}`);
    assert.ok(validateRows.length > 0, "validate step must render resultRow entries");

    // Step 3: Probe (SSE stream -> onComplete -> fmtMs)
    wizard.go(3);
    const probeNodes = globalThis.document.getElementById("wizard-body").children.at(-1).children;
    const probeBtn = probeNodes.find((n) => n.textContent === "Run probe ladder");
    assert.ok(probeBtn, "probe step must render Run probe ladder button");
    probeBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    const statusText = collectMockText(globalThis.document.getElementById("status-bar")).join(" ");
    assert.ok(statusText.includes("ms"), `probe onComplete must format duration via fmtMs: ${statusText}`);

    // Step 4: Commit existing provider (confirmDialog + Overwrite + resultRow)
    providerState.providers = [{ id: "smoke-provider" }];
    wizard.go(4);
    const commitNodes = globalThis.document.getElementById("wizard-body").children.at(-1).children;
    const commitBtn = commitNodes.find((n) => n.textContent === "Commit provider");
    assert.ok(commitBtn, "commit step must render Commit provider button");
    commitBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 10));
    const overwriteBtn = globalThis.document.body.querySelectorAll("button").find((b) => b.textContent === "Overwrite");
    assert.ok(overwriteBtn, "existing provider commit must open Overwrite confirmDialog");
    overwriteBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    const commitResultText = collectMockText(commitNodes.at(-1)).join(" ");
    assert.ok(commitResultText.includes("smoke-provider"), `commit result must render resultRow entries: ${commitResultText}`);

    // Step 5: Route (Bind route + resultRow)
    providerState.routes = { servers: [{ server_id: "alpha", port: 4444 }] };
    wizard.go(5);
    const routeNodes = globalThis.document.getElementById("wizard-body").children.at(-1).children;
    const bindBtn = routeNodes.find((n) => n.textContent === "Bind route");
    assert.ok(bindBtn, "route step must render Bind route button");
    bindBtn.click();
    await new Promise((resolve) => setTimeout(resolve, 25));
    const routeResultText = collectMockText(routeNodes.at(-1)).join(" ");
    assert.ok(routeResultText.includes("p/m"), `route bind must render resultRow entries: ${routeResultText}`);
  }
}
for (const id of pendingTimers) realClearTimeout(id);
pendingTimers.clear();
Object.assign(globalThis, prevGlobals);

console.log("responsive shell and WS-4 modularization smoke passed");
