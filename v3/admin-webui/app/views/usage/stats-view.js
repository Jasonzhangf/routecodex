// Provider usage aggregation, KPI cards, and timeseries bar chart.
import { el, fmtCompact } from "../../core.js";
import { renderBarChart, renderDonut } from "../../charts.js";
import { handlers, state } from "./context.js";

export function renderStats(stats, facets) {
  const portBody = document.querySelector("#ports-table tbody");
  const ports = [...(stats.by_port ? Object.entries(stats.by_port) : [])].sort(([a], [b]) => Number(a) - Number(b));
  portBody.replaceChildren(...ports.map(([port, item]) => {
    const failed = Number(item.provider_failures || 0);
    const cls = item.error || failed > 0 ? "status-error" : item.active ? "status-active" : "status-success";
    const row = el("tr", cls);
    row.append(
      handlers.selectionCell(String(port), null, () => handlers.selectPort(port), "port", document.getElementById("port-filter").value === port),
      numberCell(item.total), numberCell(item.active), numberCell(item.success), numberCell(item.error), numberCell(failed), numberCell(item.cancelled)
    );
    return row;
  }));
  if (!ports.length) {
    const cell = document.createElement("td");
    cell.colSpan = 7;
    const emptyRow = document.createElement("tr");
    emptyRow.appendChild(cell);
    portBody.replaceChildren(emptyRow);
  }
  const errorBody = document.querySelector("#errors-table tbody");
  // One row per (status, origin): the single "502 | 1699" row is exactly what
  // made operators read our own transport failures as provider rejections.
  // Semantic error details stay in the drawer.
  const errorRows = handlers.errorOriginRows(facets);
  errorBody.replaceChildren(...errorRows.map((item) => {
    const row = el("tr", "status-error");
    row.style.cursor = "pointer";
    row.title = item.origin
      ? `Filter requests by status code "${item.code}" from the ${item.origin} origin`
      : `Filter requests by status code "${item.code}"`;
    handlers.wireRowAction(row, () => drilldownErrorStatus(item.code, item.origin));
    const originCell = document.createElement("td");
    originCell.appendChild(handlers.errorOriginBadge(item.origin));
    row.append(el("td", null, item.code), originCell, numberCell(item.count));
    return row;
  }));
  if (!errorRows.length) {
    const cell = document.createElement("td");
    cell.colSpan = 3;
    const emptyRow = document.createElement("tr");
    emptyRow.appendChild(cell);
    errorBody.replaceChildren(emptyRow);
  }
}


export function renderProviderUsage() {
  const body = document.querySelector("#provider-usage-table tbody");
  const coverage = document.getElementById("provider-usage-coverage");
  if (!body || !coverage) return;
  const rows = state.providerUsage || [];
  if (!rows.length) {
    const cell = el("td", "empty-state", "No matching provider usage in the selected range.");
    cell.colSpan = 10;
    body.replaceChildren(el("tr", null, cell));
  } else {
    body.replaceChildren(...rows.map((item) => {
      const providerId = item.provider_id ?? null;
      const label = providerId ?? "unattributed";
      const selected = providerId != null && state.providerSel.has(providerId);
      const row = el("tr", "provider-usage-row");
      row.append(
        handlers.selectionCell(label, null, () => handlers.selectProvider(providerId), "provider", selected),
        numberCell(item.request_count),
        numberCell(item.failed_attempt_count),
        usageNumberCell(item.reported_effective_input_tokens),
        usageNumberCell(item.output_tokens),
        usageNumberCell(item.reported_total_tokens),
        usageNumberCell(item.cache_read_tokens),
        usageNumberCell(item.cache_write_tokens),
        el("td", "num", item.cache_hit_rate_percent == null ? "—" : `${Number(item.cache_hit_rate_percent).toFixed(1)}%`)
      );
      const actions = el("td", null);
      actions.appendChild(handlers.selectionButton(selected ? "Clear" : "Filter", () => handlers.selectProvider(providerId), "provider", selected));
      row.appendChild(actions);
      return row;
    }));
  }
  const range = state.providerUsageRange || {};
  const scope = state.providerUsageCoverage || {};
  const timezone = range.timezone || Intl.DateTimeFormat().resolvedOptions().timeZone;
  const formatTime = (value) => value == null ? null : new Date(Number(value)).toLocaleString(undefined, { timeZone: timezone });
  const from = formatTime(range.resolved_from_ms) ?? "open start";
  const to = formatTime(range.resolved_to_ms) ?? "open end";
  const detailStart = formatTime(scope.detail_started_epoch_ms ?? scope.retained_from_ms) ?? "unknown";
  const statsStart = formatTime(scope.statistics_started_epoch_ms) ?? "unknown";
  const source = scope.source === "durable_facts" ? "Recorded statistics" : "Retained statistics";
  const partial = scope.partial ? " · partial coverage" : "";
  coverage.textContent = `${timezone} · ${from} to ${to} · ${source} from ${statsStart} · request details from ${detailStart}${partial}`;
}

export function usageNumberCell(value) {
  return value == null ? el("td", "num", "—") : numberCell(value);
}
export function populateFacetSelect(id, facet, allLabel = "all") {
  const select = document.getElementById(id);
  const selected = select.value;
  const options = { ...facet };
  if (selected !== "all") options[selected] ??= 0;
  const all = el("option", null, allLabel); all.value = "all";
  select.replaceChildren(all, ...Object.entries(options).sort(([,a],[,b])=>b-a).map(([value]) => {
    const option = el("option", null, String(value)); option.value = String(value); return option;
  }));
  select.value = [...select.options].some((option) => option.value === selected) ? selected : "all";
}

export function numberCell(value) {
  return el("td", "num", Number(value || 0).toLocaleString());
}


export function renderStatsCards() {
  const stats = state.providerUsageSummary;
  const cards = document.getElementById("summary-cards");
  cards.replaceChildren();
  const total = Number(stats.request_count ?? stats.count ?? 0);
  const providerFails = Number(stats.failed_attempt_count ?? stats.provider_failure_count ?? 0);
  const values = [
    ["Requests", total],
    ["Success", Number(stats.success_count ?? 0)],
    ["Errors", Number(stats.error_count ?? 0), stats.error_count > 0 ? "bad" : ""],
    ["Provider fails", providerFails, providerFails > 0 ? "bad" : ""],
    ["Input tokens", fmtCompact(Number(stats.effective_input_tokens ?? stats.input_tokens ?? 0))],
    ["Output tokens", fmtCompact(Number(stats.output_tokens || 0))],
    ["Cached tokens", fmtCompact(Number(stats.cache_read_tokens ?? stats.cached_tokens ?? 0))],
    ["Total tokens", fmtCompact(Number(stats.reported_total_tokens ?? stats.total_tokens ?? 0))],
    ["Avg cache hit", stats.cache_hit_rate_percent != null ? `${Number(stats.cache_hit_rate_percent).toFixed(1)}%` : "—"],
    ["Avg duration", stats.avg_duration_ms != null ? `${Math.round(Number(stats.avg_duration_ms))} ms` : "—"],
  ];
  for (const item of values) {
    const [label, value, tone = ""] = item;
    const card = el("div", `card stat-${label.toLowerCase().replace(/\s+/g, "-")}${tone ? ` ${tone}` : ""}`);
    card.appendChild(el("div", "label", label));
    card.appendChild(el("div", `value${tone ? ` ${tone}` : ""}`, String(value)));
    cards.appendChild(card);
  }
  const donutHost = document.getElementById("status-donut");
  if (donutHost) {
    const entries = [
      ["success", Number(stats.success_count || 0)],
      ["error", Number(stats.error_count || 0)],
      ["cancelled", Number(stats.cancelled_count || 0)],
      ["active", Number(stats.active_count || 0)],
    ];
    renderDonut(donutHost, entries, "requests");
  }
}

export function renderTimeseries() {
  const chart = document.getElementById("usage-chart");
  const metric = document.getElementById("chart-metric").value;
  renderBarChart(chart, state.timeseries || [], metric, handlers.activeRange());
}

// The pager follows the active tab: Entries and Attempts each keep their own
// page number and their own server total.

export function renderAll() {
  handlers.renderTimeHint();
  handlers.renderTabCounts();
  handlers.renderRequests();
  handlers.renderPagination();
  handlers.renderSelectionSummary();
}

export function renderStatistics() {
  renderStats(state.statisticsStats, state.statisticsFacets);
  renderProviderUsage();
  renderStatsCards();
  renderTimeseries();
}

export function drilldownErrorStatus(code, origin = null) {
  // Drill into Entries with the clicked (status, origin) pair, layer-2 narrowed
  // to errors, keeping the rest of the filter rail. The origin travels with the
  // status so "502 upstream" never lands on the local 502 rows.
  state.page = 1;
  state.statusKinds = new Set([code === "499" ? "cancelled" : "error"]);
  state.errorStatusCode = code;
  state.errorOrigin = origin;
  state.tab = "entries";
  handlers.openUsageView("requests");
}


// ---------- absolute time range ----------
