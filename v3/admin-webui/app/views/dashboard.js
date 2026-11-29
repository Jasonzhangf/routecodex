// RCC V3 Admin WebUI — Dashboard view.
// feature_id: v3.admin_observability_aggregation (v3/admin-webui/app/views/dashboard.js)

import { api, el, badge, reconcileKeyedList, showStatus, startAutoRefresh, timeText } from "../core.js";
import { openPanel, wireDrawer } from "../drawer.js";
import { renderDonut, renderSparkline } from "../charts.js";
import { initShell, refreshGlobalPulse } from "../shell.js";

wireDrawer();
initShell("dashboard", {
  title: "Dashboard",
  subtitle: "Runtime status, ports, providers and traffic overview",
});

// `/api/overview` is the traffic/port summary; `/api/environment` carries the
// per-listener /health projection including build_version.
const state = {
  overview: null,
  environment: null,
  environmentError: null,
  cooldownPool: null,
  cooldownPoolError: null,
  cooldownLoaded: false,
  activeKeys: null,
  activeKeysError: null,
  activeKeysLoaded: false,
  sparkHistory: [],
};

let overviewSeq = 0;
let environmentSeq = 0;
let cooldownSeq = 0;
let activeKeysSeq = 0;
let overviewInFlight = false;
let environmentInFlight = false;
let cooldownInFlight = false;
let activeKeysInFlight = false;

function load(force = false) {
  const overviewPromise = triggerOverview(force);
  const environmentPromise = triggerEnvironment(force);
  void triggerCooldownPool(force);
  void triggerActiveKeys(force);
  // Only await overview/environment so slow or stalled observability calls never block auto-refresh ticks.
  return Promise.allSettled([overviewPromise, environmentPromise]);
}

async function triggerOverview(force = false) {
  if (!force && overviewInFlight) return;
  overviewInFlight = true;
  const seq = ++overviewSeq;
  try {
    const overview = await api("/api/overview");
    if (seq !== overviewSeq) return;
    state.overview = overview;
    const total = Number(overview?.traffic?.total_requests || 0);
    state.sparkHistory = [...state.sparkHistory.slice(-11), total];
    renderDashboard();
    refreshGlobalPulse();
  } catch (error) {
    if (seq === overviewSeq) showStatus("err", `overview failed: ${error.message}`);
  } finally {
    if (seq === overviewSeq) overviewInFlight = false;
  }
}

async function triggerEnvironment(force = false) {
  if (!force && environmentInFlight) return;
  environmentInFlight = true;
  const seq = ++environmentSeq;
  try {
    const env = await api("/api/environment");
    if (seq !== environmentSeq) return;
    state.environment = env;
    state.environmentError = null;
  } catch (error) {
    if (seq !== environmentSeq) return;
    state.environment = null;
    state.environmentError = error.message;
  } finally {
    if (seq === environmentSeq) environmentInFlight = false;
  }
  if (seq === environmentSeq && state.overview) renderDashboard();
}

async function triggerCooldownPool(force = false) {
  if (!force && cooldownInFlight) return;
  cooldownInFlight = true;
  const seq = ++cooldownSeq;
  try {
    const cd = await api("/api/observability/cooldown-pool");
    if (seq !== cooldownSeq) return;
    state.cooldownPool = cd;
    state.cooldownPoolError = null;
  } catch (error) {
    if (seq !== cooldownSeq) return;
    state.cooldownPool = null;
    state.cooldownPoolError = error?.message || "cooldown pool unavailable";
  } finally {
    if (seq === cooldownSeq) {
      state.cooldownLoaded = true;
      cooldownInFlight = false;
      renderDashboardCooldowns();
    }
  }
}

async function triggerActiveKeys(force = false) {
  if (!force && activeKeysInFlight) return;
  activeKeysInFlight = true;
  const seq = ++activeKeysSeq;
  try {
    const ak = await api("/api/routes/active-keys");
    if (seq !== activeKeysSeq) return;
    state.activeKeys = ak;
    state.activeKeysError = null;
  } catch (error) {
    if (seq !== activeKeysSeq) return;
    state.activeKeys = null;
    state.activeKeysError = error?.message || "active-key queue state unavailable";
  } finally {
    if (seq === activeKeysSeq) {
      state.activeKeysLoaded = true;
      activeKeysInFlight = false;
      renderDashboardCooldowns();
    }
  }
}

function renderDashboard() {
  const data = state.overview;
  if (!data) return;
  renderSummary(data);
  renderPorts(data);
  renderDashboardCooldowns();
  renderTraffic(data);
  renderRevisions(data);
}

function listenerFor(port) {
  const listeners = Array.isArray(state.environment?.listeners) ? state.environment.listeners : [];
  return listeners.find((item) => item.port === port) || null;
}

/** build_version comes from the listener /health probe; absent is rendered as unknown, never guessed. */
function buildVersionText(port) {
  if (state.environmentError) return `unknown (environment unavailable: ${state.environmentError})`;
  if (!state.environment) return "unknown (environment not loaded)";
  const listener = listenerFor(port);
  if (!listener) return "unknown (no /health projection for this port)";
  if (!listener.reachable) {
    return `unknown (listener unreachable: ${listener.error || `http ${listener.http_status ?? "?"}`})`;
  }
  return listener.build_version || "unknown (listener /health did not report build_version)";
}

/** Install/run drift: listener build_version vs the installed binary version. */
function buildDrift(port) {
  if (state.environmentError || !state.environment) return { kind: "neutral", label: "build drift unknown" };
  const listener = listenerFor(port);
  if (!listener || !listener.reachable || !listener.build_version) {
    return { kind: "neutral", label: "build drift unknown" };
  }
  const installed = state.environment.binary?.version ?? null;
  if (!installed) return { kind: "warn", label: "installed version unknown" };
  return listener.build_version === installed
    ? { kind: "ok", label: "build matches installed binary" }
    : { kind: "bad", label: `build drift vs installed ${installed}` };
}

function renderSummary(data) {
  const cards = document.getElementById("summary-cards");
  cards.innerHTML = "";
  const runtime = data.runtime.managed_instance;
  const runtimeState = runtime && runtime.state ? runtime.state : "unknown";
  const healthyPorts = data.runtime.ports.filter((port) => port.healthy).length;
  // Color is reserved for error states only.
  const cardsData = [
    ["Runtime", runtimeState, runtime ? runtime.instance_id : "no instance", ""],
    ["Ports", `${healthyPorts} / ${data.runtime.ports.length}`, "healthy / total", ""],
    ["Providers", data.providers.total, `${data.providers.enabled} enabled · ${data.providers.disabled} disabled`, ""],
    ["Requests (total)", data.traffic.total_requests.toLocaleString(), `daily ${data.traffic.daily_requests.toLocaleString()}`, ""],
    ["Provider errors", data.traffic.persisted_provider_errors.toLocaleString(), "", data.traffic.persisted_provider_errors > 0 ? "bad" : ""],
    ["Revisions", data.revisions.length, "", ""],
  ];
  for (const [label, value, hint, kind] of cardsData) {
    const card = el("button", "card");
    card.setAttribute("aria-haspopup", "dialog");
    card.setAttribute("aria-label", `${label} details`);
    const headRow = el("div", "card-head-row");
    headRow.appendChild(el("div", "label", label));
    if (label === "Requests (total)") {
      headRow.appendChild(renderSparkline(state.sparkHistory, { label: "requests trend" }));
    }
    card.appendChild(headRow);
    card.appendChild(el("div", kind ? `value ${kind}` : "value", value));
    if (hint) card.appendChild(el("div", "hint", hint));
    card.addEventListener("click", () => openDashboardDetail(label, data));
    cards.appendChild(card);
  }
}

function dashboardField(label, value) {
  const wrapper = el("div", "field");
  wrapper.appendChild(el("label", null, label));
  wrapper.appendChild(el("span", "v", String(value ?? "—")));
  return wrapper;
}

function openDashboardDetail(label, data) {
  if (label === "Provider errors") {
    openProviderErrorsDetail(data);
    return;
  }
  const body = document.getElementById("drawer-body");
  document.getElementById("drawer-title").textContent = label;
  body.innerHTML = "";
  const grid = el("div", "detail-grid");
  if (label === "Runtime") {
    const runtime = data.runtime.managed_instance;
    grid.appendChild(dashboardField("State", runtime?.state || "unknown"));
    grid.appendChild(dashboardField("Instance ID", runtime?.instance_id || "—"));
    if (runtime?.updated_at_epoch_ms) {
      grid.appendChild(dashboardField("Updated", new Date(runtime.updated_at_epoch_ms).toLocaleString([], { hour12: false })));
    }
  } else if (label === "Ports") {
    for (const port of data.runtime.ports) {
      const drift = buildDrift(port.port);
      grid.appendChild(dashboardField(
        `${port.server_id} :${port.port}`,
        `${port.healthy ? "healthy" : "down"} · http ${port.http_status || "unreachable"} · ${port.endpoints.join(", ")} · build ${buildVersionText(port.port)} · ${drift.label}`,
      ));
    }
    grid.appendChild(dashboardField("installed binary", state.environment?.binary?.version ?? "unknown"));
    if (state.environmentError) {
      grid.appendChild(dashboardField("environment projection", `unavailable: ${state.environmentError}`));
    }
  } else if (label === "Providers") {
    grid.appendChild(dashboardField("Total", data.providers.total));
    grid.appendChild(dashboardField("Enabled", data.providers.enabled));
    grid.appendChild(dashboardField("Disabled", data.providers.disabled));
  } else if (label === "Requests (total)") {
    grid.appendChild(dashboardField("Total requests", data.traffic.total_requests.toLocaleString()));
    grid.appendChild(dashboardField("Daily requests", data.traffic.daily_requests.toLocaleString()));
    if (data.traffic.last_request_at_epoch_ms) {
      grid.appendChild(dashboardField("Last request", new Date(data.traffic.last_request_at_epoch_ms).toLocaleString([], { hour12: false })));
    }
  } else if (label === "Revisions") {
    for (const rev of data.revisions.slice(0, 10)) {
      grid.appendChild(dashboardField(`#${rev.seq}`, `${rev.action} — ${rev.reason}`));
    }
  }
  body.appendChild(grid);
  openPanel();
}

// The drawer lists real provider error rows from the observability store
// (`status=retrying` is the failed-attempt projection). These are immutable
// attempt history; current cooldown is only readable from the Usage page's
// cooldown pool panel.
function openProviderErrorsDetail(data) {
  const body = document.getElementById("drawer-body");
  document.getElementById("drawer-title").textContent = "Provider errors";
  body.innerHTML = "";
  const grid = el("div", "detail-grid");
  grid.appendChild(dashboardField("Persisted provider errors", Number(data.traffic.persisted_provider_errors || 0).toLocaleString()));
  grid.appendChild(dashboardField("Routed targets (persisted)", Object.keys(data.traffic.route_targets || {}).length));
  const host = el("div");
  host.appendChild(el("div", "loading", "loading provider error rows…"));
  body.append(grid, host);
  openPanel();
  loadProviderErrorRows(host);
}

async function loadProviderErrorRows(host) {
  try {
    const params = new URLSearchParams();
    params.set("status", "retrying");
    params.set("page", "1");
    params.set("page_size", "25");
    params.set("sort_by", "updated_epoch_ms");
    params.set("sort_order", "desc");
    params.set("range", "all");
    const response = await api(`/api/observability/records?${params}`);
    renderProviderErrorRows(host, response);
  } catch (error) {
    host.replaceChildren(el("div", "error-summary", `provider error rows unavailable: ${error.message}`));
  }
}

function renderProviderErrorRows(host, response) {
  const rows = response.records || [];
  const total = Number(response.total || 0);
  if (!rows.length) {
    host.replaceChildren(el("div", "loading", "no provider error rows in the observability store"));
    return;
  }
  const table = el("table", "request-table");
  const head = el("tr");
  for (const label of ["When", "Port", "Provider · Key", "Model", "Status", "Error"]) {
    head.appendChild(el("th", null, label));
  }
  const thead = document.createElement("thead");
  thead.appendChild(head);
  table.appendChild(thead);
  const tbody = document.createElement("tbody");
  for (const row of rows) {
    const tr = el("tr");
    tr.appendChild(el("td", "mono", timeText(row.updated_epoch_ms)));
    tr.appendChild(el("td", null, String(row.scope?.port ?? "—")));
    tr.appendChild(el("td", null, `${row.meta?.provider ?? "—"} · ${row.meta?.auth_alias ?? "—"}`));
    tr.appendChild(el("td", null, String(row.meta?.model ?? "—")));
    tr.appendChild(el("td", "mono", String(row.meta?.provider_status ?? row.meta?.error_category ?? "—")));
    tr.appendChild(el("td", "mono", String(row.meta?.error_detail ?? row.meta?.error_category ?? "—")));
    tbody.appendChild(tr);
  }
  table.appendChild(tbody);
  host.replaceChildren(
    el("div", "muted", `Showing ${rows.length} of ${total.toLocaleString()} provider attempt failures (status=retrying). Immutable attempt history — current cooldown lives in the Usage page cooldown panel.`),
    table,
  );
}

function buildPortRow(port) {
  const row = el("div", "row");
  updatePortRow(row, port);
  return row;
}

function updatePortRow(row, port) {
  row.replaceChildren();
  const name = el("div", "name", `${port.server_id}`);
  name.appendChild(el("div", "meta", `127.0.0.1:${port.port} · ${port.endpoints.join(", ")}`));
  name.appendChild(el("div", "meta mono", `build ${buildVersionText(port.port)}`));
  row.appendChild(name);
  row.appendChild(badge(port.healthy ? "healthy" : "down"));
  const drift = buildDrift(port.port);
  row.appendChild(el("span", `badge ${drift.kind}`, drift.label));
  if (!port.healthy) row.appendChild(el("span", "meta", `http ${port.http_status || "unreachable"}`));
}

function renderPorts(data) {
  const panel = document.getElementById("ports-panel");
  if (!data.runtime.ports.length) {
    panel.replaceChildren(el("div", "loading", "no ports configured"));
    return;
  }
  const loading = panel.querySelector(".loading");
  if (loading) loading.remove();
  reconcileKeyedList(
    panel,
    data.runtime.ports,
    (port) => `${port.server_id}:${port.port}`,
    buildPortRow,
    updatePortRow,
  );
}

function safeText(value, fallback = "") {
  if (typeof value === "string") return value;
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  return fallback;
}

function finiteScore(value) {
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function renderScoreBar(scoreMilli) {
  const numeric = finiteScore(scoreMilli);
  if (numeric === null) {
    return el("span", "muted", "score n/a");
  }
  const score = Math.max(10, Math.min(150, numeric));
  const wrap = el("span", "score-cell");
  const track = el("span", "score-bar-track");
  const fill = el("span", `score-bar-fill ${score < 50 ? "bad" : score < 85 ? "warn" : ""}`);
  fill.style.width = `${Math.round(((score - 10) / 140) * 100)}%`;
  track.appendChild(fill);
  wrap.append(track, el("span", "mono", `${score}`));
  return wrap;
}

function renderDashboardCooldowns() {
  const panel = document.getElementById("dashboard-cooldowns-panel");
  if (!panel) return;
  const listeners = Array.isArray(state.cooldownPool?.listeners) ? state.cooldownPool.listeners : [];
  const cooldownEntries = [];
  for (const listener of listeners) {
    for (const entry of listener.entries || []) {
      cooldownEntries.push({ port: listener.port ?? listener.listener_port ?? "—", ...entry });
    }
  }
  const pools = Array.isArray(state.activeKeys?.pools) ? state.activeKeys.pools : [];
  const healthItems = [];
  let missingScoreCount = 0;
  for (const pool of pools) {
    if (!pool || typeof pool !== "object") continue;
    const serverId = safeText(pool.server_id);
    const routingGroupId = safeText(pool.routing_group_id);
    const poolId = safeText(pool.pool_id);
    for (const item of Array.isArray(pool.health) ? pool.health : []) {
      if (!item || typeof item !== "object") continue;
      const score = finiteScore(item.score_milli);
      const hasScore = score !== null;
      if (!hasScore) missingScoreCount += 1;
      if (item.eligible === false || (score != null && score < 100) || !hasScore) {
        healthItems.push({
          ...item,
          server_id: serverId,
          routing_group_id: routingGroupId,
          pool_id: poolId,
        });
      }
    }
  }
  const queueErrors = Array.isArray(state.activeKeys?.errors) ? state.activeKeys.errors : [];
  const unavailableMessages = [];
  if (state.cooldownPoolError) unavailableMessages.push(`Cooldown pool unavailable: ${state.cooldownPoolError}`);
  if (state.activeKeysError) unavailableMessages.push(`Active-key queue state unavailable: ${state.activeKeysError}`);
  if (missingScoreCount > 0) unavailableMessages.push(`Score unavailable for ${missingScoreCount} active-key member(s).`);
  for (const err of queueErrors) {
    if (!err || typeof err !== "object") continue;
    unavailableMessages.push(`Listener ${safeText(err.server_id, "unknown")} queue unavailable (${safeText(err.status, "error")}): ${safeText(err.error, "control error")}`);
  }
  const pendingMessages = [];
  if (!state.cooldownLoaded) pendingMessages.push("Loading cooldown pool…");
  if (!state.activeKeysLoaded) pendingMessages.push("Loading active-key queue state…");
  const statusMessages = [...unavailableMessages, ...pendingMessages];
  if (!cooldownEntries.length && !healthItems.length && !statusMessages.length) {
    panel.replaceChildren(el("div", "muted", "No active cooldowns or degraded active-key members reported."));
    return;
  }
  if (!cooldownEntries.length && !healthItems.length) {
    const host = el("div", "stack");
    for (const msg of statusMessages) host.appendChild(el("div", "muted", msg));
    panel.replaceChildren(host);
    return;
  }
  const table = el("table", "request-table responsive-table");
  const thead = document.createElement("thead");
  const headRow = el("tr");
  for (const h of ["Identity", "Port / Pool", "Status", "score_milli", "Remaining / Reason"]) {
    headRow.appendChild(el("th", null, h));
  }
  thead.appendChild(headRow);
  const tbody = document.createElement("tbody");
  for (const entry of cooldownEntries) {
    const tr = el("tr");
    const idTd = el("td", "mono", `${entry.provider_id || "—"} / ${entry.auth_alias || "—"} (${entry.model_id || "—"})`);
    idTd.dataset.label = "Identity";
    const portTd = el("td", "mono", `:${entry.port}`);
    portTd.dataset.label = "Port / Pool";
    const statusTd = el("td");
    statusTd.dataset.label = "Status";
    statusTd.appendChild(badge("warn"));
    const scoreTd = el("td");
    scoreTd.dataset.label = "score_milli";
    scoreTd.appendChild(renderScoreBar(entry.score_milli));
    const reasonTd = el("td", "muted", `${entry.kind || "cooldown"} · ${entry.remaining_ms ? `${Math.ceil(entry.remaining_ms / 1000)}s` : entry.reason || "active"}`);
    reasonTd.dataset.label = "Remaining / Reason";
    tr.append(idTd, portTd, statusTd, scoreTd, reasonTd);
    tbody.appendChild(tr);
  }
  for (const item of healthItems) {
    const tr = el("tr");
    const idTd = el("td", "mono", `${safeText(item.provider_id, "—")} / ${safeText(item.auth_alias, "—")} (${safeText(item.model_id, "—")})`);
    idTd.dataset.label = "Identity";
    const poolLabelParts = [];
    if (item.server_id) poolLabelParts.push(item.server_id);
    if (item.routing_group_id && item.routing_group_id !== item.server_id) poolLabelParts.push(item.routing_group_id);
    if (item.pool_id) poolLabelParts.push(item.pool_id);
    const poolTd = el("td", "mono", poolLabelParts.join(" / ") || "—");
    poolTd.dataset.label = "Port / Pool";
    const statusTd = el("td");
    statusTd.dataset.label = "Status";
    const hasScore = finiteScore(item.score_milli) !== null;
    statusTd.appendChild(badge(item.eligible === false || !hasScore ? "warn" : "ok"));
    const scoreTd = el("td");
    scoreTd.dataset.label = "score_milli";
    scoreTd.appendChild(renderScoreBar(item.score_milli));
    const reasonTd = el("td", "muted", safeText(item.reason) || (!hasScore ? "score unavailable" : "degraded weight"));
    reasonTd.dataset.label = "Remaining / Reason";
    tr.append(idTd, poolTd, statusTd, scoreTd, reasonTd);
    tbody.appendChild(tr);
  }
  table.append(thead, tbody);
  if (statusMessages.length) {
    const wrap = el("div", "stack");
    for (const msg of statusMessages) wrap.appendChild(el("div", "muted", msg));
    wrap.appendChild(table);
    panel.replaceChildren(wrap);
    return;
  }
  panel.replaceChildren(table);
}

function renderTraffic(data) {
  const targets = data.traffic.route_targets;
  const entries = Object.entries(targets).sort((a, b) => b[1] - a[1]);
  const panel = document.getElementById("traffic-panel");
  panel.innerHTML = "";
  if (!entries.length) {
    panel.appendChild(el("div", "loading", "no routed records in persisted store"));
    return;
  }
  const max = entries[0][1];
  for (const [target, count] of entries) {
    const row = el("div", "row");
    const name = el("div", "name", target);
    name.appendChild(el("div", "meta", `${count.toLocaleString()} requests`));
    row.appendChild(name);
    const meter = el("div", "traffic-meter");
    const fill = el("span");
    fill.style.width = `${Math.max(4, Math.round((count / max) * 100))}%`;
    meter.appendChild(fill);
    row.appendChild(meter);
    panel.appendChild(row);
  }
  const donutHost = document.getElementById("traffic-donut");
  if (donutHost) renderDonut(donutHost, entries, "routes");
}

function renderRevisions(data) {
  const panel = document.getElementById("revisions-panel");
  panel.innerHTML = "";
  if (!data.revisions.length) {
    panel.appendChild(el("div", "loading", "no revisions yet"));
    return;
  }
  const list = el("div", "rev-list");
  for (const rev of data.revisions) {
    const row = el("div", "rev");
    row.appendChild(el("span", "seq", `#${rev.seq}`));
    row.appendChild(el("span", "ts", rev.ts));
    row.appendChild(el("span", null, `${rev.action} — ${rev.reason}`));
    list.appendChild(row);
  }
  panel.appendChild(list);
}

document.getElementById("refresh-btn").addEventListener("click", () => load(true));
startAutoRefresh(() => load(false));
load(true);
