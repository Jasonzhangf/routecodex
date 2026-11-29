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

console.log("responsive shell and WS-4 modularization smoke passed");
