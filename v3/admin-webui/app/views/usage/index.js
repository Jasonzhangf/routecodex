// RCC V3 Admin WebUI — Usage (Requests) view entry.
// feature_id: v3.admin_observability_aggregation (v3/admin-webui/app/views/usage/index.js)
import { getAdminToken, showStatus, startAutoRefresh } from "../../core.js";
import { initShell } from "../../shell.js";
import { handlers, state } from "./context.js";
import {
  activeRange, applyAttemptViewParams, buildQueryParams, errorOriginBadge, errorOriginRows,
  errorPairKey, loadErrors, loadRecords, loadStatistics,
} from "./state-filter.js";
import { initCooldownAddForm, loadCooldown, tickCooldowns } from "./cooldown-view.js";
import { closeDetailModal, openRequestDetail, renderDetailCooldown, startDetailCountdown, stopDetailCountdown } from "./attempt-modal.js";
import {
  activePagination, applyAbsoluteTime, clearAbsoluteTime, copyFilteredTSV, copyTSV,
  exportCSV, exportFilteredCSV, renderFacetFilters, renderPagination, renderRequests,
  renderSelection, renderSelectionSummary, renderTabCounts, renderTimeHint,
  resetSelectionAndPage, selectPort, selectProvider, selectionButton, selectionCell,
  setSortMode, wireRowAction,
} from "./requests-view.js";
import { drilldownErrorStatus, renderAll, renderProviderUsage, renderStatistics, renderStats, renderTimeseries } from "./stats-view.js";

initShell("usage", {
  title: "Usage",
  subtitle: "Inspect requests, provider usage and cooldowns",
});

handlers.load = load;
handlers.loadRecords = loadRecords;
handlers.loadStatistics = loadStatistics;
handlers.loadCooldown = loadCooldown;
handlers.renderRequests = renderRequests;
handlers.renderStats = renderStats;
handlers.renderTabCounts = renderTabCounts;
handlers.renderFacetFilters = renderFacetFilters;
handlers.renderProviderUsage = renderProviderUsage;
handlers.renderPagination = renderPagination;
handlers.renderSelectionSummary = renderSelectionSummary;
handlers.renderSelection = renderSelection;
handlers.renderAll = renderAll;
handlers.renderStatistics = renderStatistics;
handlers.renderTimeHint = renderTimeHint;
handlers.openRequestDetail = openRequestDetail;
handlers.openUsageView = openUsageView;
handlers.renderDetailCooldown = renderDetailCooldown;
handlers.startDetailCountdown = startDetailCountdown;
handlers.stopDetailCountdown = stopDetailCountdown;
handlers.selectProvider = selectProvider;
handlers.selectPort = selectPort;
handlers.errorOriginBadge = errorOriginBadge;
handlers.errorPairKey = errorPairKey;
handlers.errorOriginRows = errorOriginRows;
handlers.drilldownErrorStatus = drilldownErrorStatus;
handlers.activeRange = activeRange;
handlers.buildQueryParams = buildQueryParams;
handlers.applyAttemptViewParams = applyAttemptViewParams;
handlers.renderTimeseries = renderTimeseries;
handlers.wireRowAction = wireRowAction;
handlers.selectionButton = selectionButton;
handlers.selectionCell = selectionCell;

export function load() {
  if (state.view === "statistics") return loadStatistics();
  if (state.view === "cooldown") return loadCooldown();
  return loadRecords();
}

export function openUsageView(view) {
  state.view = view;
  for (const button of document.querySelectorAll("[data-usage-view]")) {
    const active = button.dataset.usageView === view;
    button.setAttribute("aria-pressed", String(active));
    document.getElementById(button.getAttribute("aria-controls")).hidden = !active;
  }
  document.getElementById("usage-period").hidden = view === "cooldown";
  document.getElementById("usage-request-filters").hidden = view !== "requests";
  load();
}


// ---------- error-detail modal wiring ----------
for (const id of ["time-from", "time-to"]) document.getElementById(id)?.addEventListener("change", applyAbsoluteTime);
document.getElementById("time-clear")?.addEventListener("click", clearAbsoluteTime);
document.getElementById("page-prev")?.addEventListener("click", () => {
  const { attempts, page } = activePagination();
  if (page <= 1) return;
  if (attempts) state.attemptsPage = page - 1;
  else state.page = page - 1;
  loadRecords();
});
document.getElementById("page-size")?.addEventListener("change", (event) => {
  state.pageSize = Number(event.currentTarget.value);
  state.page = 1;
  state.attemptsPage = 1;
  loadRecords();
});
document.getElementById("page-next")?.addEventListener("click", () => {
  const { attempts, page, total } = activePagination();
  const pages = Math.max(1, Math.ceil(total / state.pageSize));
  if (page >= pages) return;
  if (attempts) state.attemptsPage = page + 1;
  else state.page = page + 1;
  loadRecords();
});
document.getElementById("sort-mode")?.addEventListener("click", (event) => {
  const btn = event.target.closest("button[data-mode]");
  if (!btn) return;
  setSortMode(btn.dataset.mode);
  state.page = 1;
  loadRecords();
});
for (const id of ["copy-tsv-bar"]) document.getElementById(id)?.addEventListener("click", copyTSV);
for (const id of ["export-csv-bar"]) document.getElementById(id)?.addEventListener("click", exportCSV);
document.getElementById("copy-tsv-top")?.addEventListener("click", copyFilteredTSV);
document.getElementById("export-csv-top")?.addEventListener("click", exportFilteredCSV);
document.getElementById("sel-clear")?.addEventListener("click", () => {
  state.selection.clear();
  renderSelection();
  renderRequests();
});
document.getElementById("error-detail-close")?.addEventListener("click", closeDetailModal);
document.getElementById("detail-backdrop")?.addEventListener("click", closeDetailModal);
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") closeDetailModal();
});

// ---------- live mode (SSE) ----------
// GET /api/observability/stream?cursor=<seq> decides *when* to re-read the
// filtered query; the server stays the single owner of filter semantics.
// Polling remains the default and resumes whenever live mode is off.

let liveReloadTimer = null;

export function setLiveState(text, tone = "") {
  const node = document.getElementById("live-state");
  if (!node) return;
  node.textContent = text;
  node.className = `live-state${tone ? ` ${tone}` : ""}`;
}

export function scheduleLiveReload() {
  if (liveReloadTimer) return;
  liveReloadTimer = setTimeout(() => {
    liveReloadTimer = null;
    if (state.live && state.view === "requests") loadRecords();
  }, 400);
}

export function handleSseFrame(frame) {
  let event = "message";
  const dataLines = [];
  for (const rawLine of frame.split("\n")) {
    const line = rawLine.replace(/\r$/, "");
    if (line.startsWith("event:")) event = line.slice(6).trim();
    else if (line.startsWith("data:")) dataLines.push(line.slice(5).trim());
  }
  if (!dataLines.length) return;
  let payload = null;
  try {
    payload = JSON.parse(dataLines.join("\n"));
  } catch (_error) {
    payload = null;
  }
  if (!payload) return;
  if (typeof payload.seq === "number") state.liveCursor = payload.seq;
  state.liveLastEventAtMs = Date.now();
  if (payload.error) {
    setLiveState(`stream error: ${payload.error}`, "err");
    showStatus("err", `live stream reported: ${payload.error}`);
    return;
  }
  if (event === "row") {
    state.liveEvents += 1;
    setLiveState(`live · ${state.liveEvents} rows · seq ${state.liveCursor}`, "on");
    scheduleLiveReload();
  } else if (event === "heartbeat") {
    setLiveState(`live · waiting · seq ${state.liveCursor}`, "on");
  }
}

export async function readSseStream(reader) {
  const decoder = new TextDecoder();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });
    buffer = buffer.replace(/\r\n/g, "\n");
    let index = buffer.indexOf("\n\n");
    while (index !== -1) {
      const frame = buffer.slice(0, index);
      buffer = buffer.slice(index + 2);
      handleSseFrame(frame);
      index = buffer.indexOf("\n\n");
    }
  }
}

export async function startLive() {
  if (state.live) return;
  state.live = true;
  state.liveLastEventAtMs = Date.now();
  const controller = new AbortController();
  state.liveAbort = controller;
  setLiveState("connecting…", "on");
  const headers = { Accept: "text/event-stream" };
  const token = getAdminToken();
  if (token) headers["x-routecodex-admin-token"] = token;
  // No cursor on the first connect: the stream tails from its current
  // high-water mark and the first heartbeat seeds the cursor for reconnects.
  const cursor = state.liveCursor > 0 ? `?cursor=${state.liveCursor}` : "";
  try {
    const response = await fetch(`/api/observability/stream${cursor}`, {
      headers,
      signal: controller.signal,
    });
    if (!response.ok || !response.body) {
      throw new Error(`stream unavailable (${response.status})`);
    }
    setLiveState(`live · seq ${state.liveCursor}`, "on");
    await readSseStream(response.body.getReader());
    if (state.live) stopLive("live stream ended");
  } catch (error) {
    if (controller.signal.aborted) return;
    stopLive(`live stream failed: ${error.message}`);
  }
}

export function stopLive(message) {
  state.live = false;
  if (liveReloadTimer) {
    clearTimeout(liveReloadTimer);
    liveReloadTimer = null;
  }
  if (state.liveAbort) {
    state.liveAbort.abort();
    state.liveAbort = null;
  }
  const toggle = document.getElementById("live-mode");
  if (toggle) toggle.checked = false;
  setLiveState(message ? `stream error: ${message}` : "polling", message ? "err" : "");
  if (message) showStatus("err", `${message}; reverted to polling`);
}

// The stream emits a heartbeat at least once per second while idle, so a
// silence longer than 3 s is real evidence that live mode is stale.
export function tickLiveLiveness() {
  if (!state.live || !state.liveLastEventAtMs) return;
  const silentMs = Date.now() - state.liveLastEventAtMs;
  if (silentMs > 3000) {
    setLiveState(`live · stale (no heartbeat for ${Math.round(silentMs / 1000)} s)`, "err");
  }
}

document.getElementById("live-mode").addEventListener("change", (event) => {
  if (event.currentTarget.checked) startLive();
  else stopLive();
});

// The add form is static and survives the 5 s pool refresh; its port options
// are repopulated on every render while the operator keeps typing.
initCooldownAddForm();
document.getElementById("timezone").value = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
document.getElementById("usage-filters").open = !window.matchMedia("(max-width: 1000px)").matches;
renderSelectionSummary();

// Polling stays the fallback path and is suppressed while the stream is live.
startAutoRefresh(() => {
  if (!state.live && state.view === "requests") loadRecords();
  if (state.view === "cooldown" || state.detailKey) loadCooldown();
}, 5000);
setInterval(() => {
  tickCooldowns();
  tickLiveLiveness();
}, 1000);

load();
