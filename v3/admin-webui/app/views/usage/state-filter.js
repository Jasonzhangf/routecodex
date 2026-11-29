// Query building, facet filtering, selection state, and time range controls.
import { api, el } from "../../core.js";
import {
  endpointLabel, handlers, metaValue, setUsageNotice, state,
} from "./context.js";

export function activeRange() {
  if (state.timeFrom != null || state.timeTo != null) return "all";
  const period = document.getElementById("calendar-period").value;
  return period === "day" ? "today" : "all";
}

export function applyTimeRange(params) {
  params.set("range", activeRange());
  params.set("timezone_offset_minutes", String(new Date().getTimezoneOffset()));
  const period = state.timeFrom != null || state.timeTo != null
    ? "custom"
    : document.getElementById("calendar-period").value;
  const timezone = document.getElementById("timezone").value.trim();
  const grain = document.getElementById("chart-grain").value;
  const anchor = document.getElementById("calendar-anchor").value;
  params.set("calendar_period", period);
  if (timezone) params.set("timezone", timezone);
  if (grain) params.set("grain", grain);
  if (anchor) params.set("anchor_date", anchor);
  if (state.timeFrom != null) params.set("time_from_ms", String(state.timeFrom));
  if (state.timeTo != null) params.set("time_to_ms", String(state.timeTo));
}

// Single owner of the record query parameters: the table load, the export and
// the error-example probes all build the same filtered query.
export function buildQueryParams(page, includeUsage = false) {
  const params = new URLSearchParams();
  params.set("page", String(page));
  params.set("page_size", String(state.pageSize));
  if (!includeUsage) params.set("include_provider_usage", "false");
  applyTimeRange(params);
  const sortMode = state.sortMode;
  if (sortMode === "time") {
    params.set("sort_by", "started_epoch_ms");
    params.set("sort_order", "desc");
  } else if (sortMode === "code") {
    params.set("sort_by", "result");
    params.set("sort_order", "desc");
  } else {
    params.set("sort_by", document.getElementById("sort-field").value);
    params.set("sort_order", document.getElementById("sort-order").value);
  }
  const port = document.getElementById("port-filter").value;
  if (port !== "all") params.set("port", port);
  const model = document.getElementById("model-filter").value;
  if (model !== "all") params.set("model", model);
  const endpoint = document.getElementById("endpoint-filter").value;
  if (endpoint !== "all") params.set("endpoint", endpoint);
  const route = document.getElementById("route-filter").value.trim();
  if (route) params.set("route", route);
  const protocol = document.getElementById("protocol-filter").value;
  if (protocol !== "all") params.set("entry_protocol", protocol);
  const mode = document.getElementById("mode-filter").value;
  if (mode !== "all") params.set("execution_mode", mode);
  const search = document.getElementById("search-filter").value.trim();
  if (search) params.set("search", search);
  if (state.providerSel.size) params.set("provider_ids", JSON.stringify([...state.providerSel]));
  const [status] = state.statusKinds;
  if (status) params.set("status", status);
  if (state.errorStatusCode) params.set("error_status_code", state.errorStatusCode);
  if (state.errorOrigin) params.set("error_origin", state.errorOrigin);
  return params;
}

export function applyAttemptViewParams(params) {
  params.set("status", "retrying");
  params.set("view", "attempts");
  params.set("sort_by", "updated_epoch_ms");
  params.set("sort_order", "desc");
  return params;
}

let recordsQuery;
let renderedRecordsKey;
export async function loadRecords() {
  const tab = state.tab;
  const params = buildQueryParams(tab === "attempts" ? state.attemptsPage : state.page);
  if (tab === "attempts") applyAttemptViewParams(params);
  else params.set("view", "requests");
  const key = `${tab}:${params}`;
  if (recordsQuery?.key === key) return;
  recordsQuery?.controller.abort();
  const controller = new AbortController();
  const { signal } = controller;
  recordsQuery = { key, controller };
  const panel = document.getElementById("requests-panel");
  const changed = renderedRecordsKey !== key;
  if (changed) {
    panel.hidden = true;
    document.getElementById("requests-pagination").hidden = true;
    document.getElementById("selection-bar").classList.toggle("show", false);
    for (const id of ["export-csv-top", "copy-tsv-top"]) document.getElementById(id).disabled = true;
    setUsageNotice("requests", `Loading ${tab === "entries" ? "requests" : tab}…`);
  }
  handlers.renderTabCounts();
  try {
    const response = await api(`/api/observability/records?${params}`, { signal });
    if (signal.aborted) return;
    if (tab === "attempts") {
      state.attemptRecords = response.records || [];
      state.attemptsTotal = Number(response.total || 0);
    } else {
      state.records = response.records || [];
      state.total = Number(response.total || 0);
    }
    state.stats = response.stats || {};
    state.facets = response.facets || {};
    state.listenerPorts = response.listener_ports || [];
    const errors = errorOriginRows(state.facets);
    state.errorFacets = errors.sort((a, b) => b.count - a.count);
    state.errorStatuses = errors.reduce((sum, item) => sum + item.count, 0);
    if (changed) state.errorExamples = {};
    renderedRecordsKey = key;
    panel.hidden = false;
    setUsageNotice("requests");
    handlers.renderFacetFilters();
    handlers.renderAll();
    if (tab === "errors") {
      const examples = await loadErrors(params, signal);
      if (signal.aborted) return;
      state.errorExamples = examples;
      handlers.renderRequests();
    }
  } catch (error) {
    if (signal.aborted) return;
    setUsageNotice("requests", `Could not load ${tab === "entries" ? "requests" : tab}: ${error.message}`, loadRecords);
  } finally {
    if (recordsQuery?.controller === controller) recordsQuery = null;
  }
}

let statisticsQuery;
let renderedStatisticsKey;
export async function loadStatistics() {
  const params = buildQueryParams(1, true);
  params.set("view", "requests");
  params.set("page_size", "1");
  const key = String(params);
  if (statisticsQuery?.key === key) return;
  statisticsQuery?.controller.abort();
  const controller = new AbortController();
  const { signal } = controller;
  statisticsQuery = { key, controller };
  const content = document.getElementById("statistics-content");
  if (renderedStatisticsKey !== key) content.hidden = true;
  setUsageNotice("statistics", "Loading statistics…");
  try {
    const response = await api(`/api/observability/records?${params}`, { signal });
    if (signal.aborted) return;
    state.statisticsStats = response.stats || {};
    state.statisticsFacets = response.facets || {};
    state.timeseries = response.provider_usage?.timeseries?.map((bucket) => ({
      ...bucket,
      count: bucket.request_count,
      total_tokens: bucket.reported_total_tokens,
      input_tokens: bucket.effective_input_tokens,
      cached_tokens: bucket.cache_read_tokens,
    })) || response.timeseries || [];
    state.providerUsage = (response.provider_usage?.by_provider || [])
      .filter((item) => item.provider_id !== "");
    state.providerUsageSummary = response.provider_usage?.summary || state.statisticsStats;
    state.providerUsageRange = response.provider_usage?.range || null;
    state.providerUsageCoverage = response.provider_usage?.coverage || null;
    renderedStatisticsKey = key;
    content.hidden = false;
    setUsageNotice("statistics");
    handlers.renderStatistics();
  } catch (error) {
    if (signal.aborted) return;
    setUsageNotice("statistics", `Could not load statistics: ${error.message}`, loadStatistics);
  } finally {
    if (statisticsQuery?.controller === controller) statisticsQuery = null;
  }
}

// ---------- error origin ----------
// `facets.error_status_origins` is the frozen contract's answer to "how many of
// these 502s were the provider's, and how many were ours". Each (status, origin)
// pair becomes its own row so the two can never be read as one number again.

// Display order inside one status: the provider's own rejections first.
const ERROR_ORIGIN_ORDER = ["upstream", "local", "unknown"];

// Colour is a hint only; the badge always carries the origin as text so the
// column still reads correctly in greyscale.
const ERROR_ORIGIN_BADGE_KIND = { upstream: "warn", local: "bad", unknown: "neutral" };

export function errorOriginBadge(origin) {
  if (!origin) return el("span", "muted", "—");
  return el("span", `badge ${ERROR_ORIGIN_BADGE_KIND[origin] || "neutral"}`, origin);
}

// Stable key for the per-pair sample-detail map.
export function errorPairKey(item) {
  return item.origin ? `${item.code}|${item.origin}` : String(item.code);
}

// One row per (status, origin): numeric status ascending, then upstream before
// local before unknown. The listener emits only the origins it actually
// observed, so the zero-count filter below is defensive rather than
// load-bearing: it exists so a listener that ever does seed all three keys
// cannot produce a "502 | unknown | 0" noise row.
// Fallback: an older listener that does not send `error_status_origins` keeps
// the previous single-origin rows rather than rendering an empty table.
export function errorOriginRows(facets) {
  const byStatus = facets?.error_status_origins;
  if (byStatus && typeof byStatus === "object" && Object.keys(byStatus).length) {
    return Object.keys(byStatus)
      .sort((left, right) => Number(left) - Number(right))
      .flatMap((code) => ERROR_ORIGIN_ORDER
        .map((origin) => ({ code, origin, count: Number(byStatus[code]?.[origin] || 0) }))
        .filter((item) => item.count > 0));
  }
  return Object.entries(facets?.error_status_codes || {})
    .map(([code, count]) => ({ code, origin: null, count: Number(count || 0) }))
    .sort((left, right) => Number(left.code) - Number(right.code));
}

export async function loadErrors(query, signal) {
  const examples = await Promise.all(state.errorFacets.map(async (item) => {
    const params = new URLSearchParams(query);
    params.set("page", "1");
    params.set("page_size", "1");
    params.set("status", item.code === "499" ? "cancelled" : "error");
    params.set("error_status_code", item.code);
    if (item.origin) params.set("error_origin", item.origin);
    try {
      const path = "/api/observability/records";
      const response = await api(`${path}?${params}`, { signal });
      let first = response.records?.[0];
      if (!first && item.code !== "499") {
        params.set("view", "attempts");
        const attempts = await api(`${path}?${params}`, { signal });
        first = attempts.records?.[0];
      }
      return [errorPairKey(item), first?.meta?.error_detail || first?.meta?.error_category || "—"];
    } catch {
      return [errorPairKey(item), "Unavailable"];
    }
  }));
  return Object.fromEntries(examples);
}
