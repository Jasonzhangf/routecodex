// Requests, Attempts, and Errors tables, filter rail, pagination, and CSV/TSV export.
import { api, badge, copyText, el, fmtCompact, fmtMs, showStatus, timeText } from "../../core.js";
import { populateFacetSelect } from "./stats-view.js";
import {
  applyTableWidths, attachColumnResizers, comboOf, compareCodes, compactErrorReason,
  compactFinishReason, endpointLabel, groupRank, handlers, hitRateText, loadTableWidths, metaValue,
  rowStableKey, rowType, state, statusOf, statusText, usageText,
} from "./context.js";

export function checkCell(row) {
  const td = el("td", "col-check");
  const input = el("input");
  input.type = "checkbox";
  const stableKey = rowStableKey(row);
  input.checked = state.selection.has(stableKey);
  input.setAttribute("aria-label", `Select row ${timeText(row.started_epoch_ms)} ${statusText(row)} ${metaValue(row, "model")}`);
  input.addEventListener("click", (event) => event.stopPropagation());
  input.addEventListener("change", () => {
    input.checked ? state.selection.add(stableKey) : state.selection.delete(stableKey);
    renderSelection();
  });
  td.appendChild(input);
  return td;
}


export function wireRowAction(row, activate) {
  row.tabIndex = 0;
  row.addEventListener("click", activate);
  row.addEventListener("keydown", (event) => {
    if (event.target !== row || event.key !== "Enter") return;
    event.preventDefault();
    activate();
  });
}

export function requestRow(row) {
  const tr = el("tr");
  tr.dataset.requestKey = row.request_key;
  tr.dataset.rowKey = rowStableKey(row);
  tr.style.cursor = "pointer";
  wireRowAction(tr, () => handlers.openRequestDetail(row));
  tr.appendChild(checkCell(row));
  tr.appendChild(el("td", "mono", timeText(row.started_epoch_ms)));
  const port = row.scope?.port;
  tr.appendChild(selectionCell(String(port ?? "—"), "col-port", () => handlers.selectPort(port), "port"));
  const code = statusText(row);
  const kind = statusOf(row);
  const codeCell = el("td", "col-code");
  codeCell.appendChild(el("span", kind === "error" ? "status-text error" : "mono", code));
  codeCell.title = row.meta?.error_category ? `${row.meta.error_category}: ${row.meta.error_detail || ""}`.trim() : kind;
  tr.appendChild(codeCell);
  const modelCell = el("td", "col-model");
  const providerId = providerIdOf(row);
  const providerButton = selectionButton(metaValue(row, "provider"), () => handlers.selectProvider(providerId), "provider");
  providerButton.disabled = providerId == null;
  providerButton.title = providerId ? `Filter by provider ${providerId}` : "Provider id unavailable for this row";
  const model = el("span", null, `/${metaValue(row, "model")}`);
  const key = el("span", "key", ` · ${metaValue(row, "auth_alias")}`);
  modelCell.append(providerButton, model, key);
  tr.appendChild(modelCell);
  if ((state.entriesGroup || "pool") === "reason") {
    tr.appendChild(el("td", "col-route", metaValue(row, "route_reason")));
  } else {
    tr.appendChild(el("td", "col-pool", metaValue(row, "pool")));
  }
  const usage = row.usage || {};
  const usageCell = el("td", "mono col-usage");
  usageCell.appendChild(el("div", "usage-value", usageText(usage)));
  usageCell.appendChild(el("div", "hit-rate", hitRateText(usage)));
  tr.appendChild(usageCell);
  tr.appendChild(el("td", "num mono", fmtMs(row.duration_ms)));
  tr.appendChild(copyCell(row));
  return tr;
}

// Per-row copy affordance: copies the request id plus the error detail, which
// is what an operator pastes into an issue or a log search.
export function copyCell(row) {
  const td = el("td", "col-copy");
  const button = el("button", "btn row-copy", "copy");
  button.title = "Copy request id and error detail";
  button.setAttribute("aria-label", `Copy request id ${row.meta?.request_id || row.request_key}`);
  button.addEventListener("click", async (event) => {
    event.stopPropagation();
    const text = [
      `request_id: ${row.meta?.request_id || row.request_key}`,
      `request_key: ${row.request_key}`,
      `status: ${statusText(row)}`,
      `error: ${row.meta?.error_detail || row.meta?.error_category || "—"}`,
    ].join("\n");
    const ok = await copyText(text);
    showStatus(ok ? "ok" : "err", ok ? "Copied request id and error detail." : "Clipboard unavailable (browser permission denied).");
  });
  td.appendChild(button);
  return td;
}

export function groupHeadRow(code, groupRows) {
  const tr = el("tr", "group-head" + (state.collapsed.has(code) ? " collapsed" : ""));
  const td = el("td");
  td.colSpan = 9;
  const btn = el("button", "group-head-btn");
  btn.type = "button";
  btn.setAttribute("aria-expanded", String(!state.collapsed.has(code)));
  btn.appendChild(el("span", "caret", "▾"));
  btn.appendChild(el("span", "code" + (groupRank(code) === 0 ? " error" : ""), code));
  const latest = groupRows[0] ? ` · latest ${timeText(Math.max(...groupRows.map((row) => row.started_epoch_ms || 0)))}` : "";
  btn.appendChild(el("span", "n", `${groupRows.length} rows${latest}`));
  const excludedCount = state.excluded[code]?.size || 0;
  if (excludedCount) btn.appendChild(el("span", "exclude-chip", `${excludedCount} excluded`));
  btn.addEventListener("click", () => {
    state.collapsed.has(code) ? state.collapsed.delete(code) : state.collapsed.add(code);
    renderRequests();
  });
  td.appendChild(btn);
  const actions = el("span", "group-actions");
  const excludeBtn = el("button", "btn", "Exclude…");
  excludeBtn.type = "button";
  excludeBtn.setAttribute("aria-expanded", String(state.openExclude === code));
  excludeBtn.addEventListener("click", (event) => {
    event.stopPropagation();
    state.openExclude = state.openExclude === code ? null : code;
    renderRequests();
  });
  actions.appendChild(excludeBtn);
  td.appendChild(actions);
  tr.appendChild(td);
  return tr;
}

export function excludeRowEl(code, groupRows) {
  const tr = el("tr", "exclude-row");
  const td = el("td");
  td.colSpan = 9;
  const list = el("div", "exclude-list");
  const combos = new Map();
  for (const row of groupRows) combos.set(comboOf(row), (combos.get(comboOf(row)) || 0) + 1);
  for (const [combo, count] of [...combos.entries()].sort((a, b) => b[1] - a[1])) {
    const label = el("label", "filter-item");
    const input = el("input");
    input.type = "checkbox";
    input.checked = state.excluded[code]?.has(combo) || false;
    input.addEventListener("change", () => {
      const bucket = state.excluded[code] || (state.excluded[code] = new Set());
      input.checked ? bucket.add(combo) : bucket.delete(combo);
      renderRequests();
    });
    label.append(input, el("span", null, combo), el("span", "n", String(count)));
    list.appendChild(label);
  }
  list.appendChild(el("span", "mono muted", "checked = hide that provider/model/key within this group"));
  td.appendChild(list);
  tr.appendChild(td);
  return tr;
}


export function renderRequests() {
  const panel = document.getElementById("requests-panel");
  const tab = state.tab || "entries";
  const subBar = document.getElementById("entries-sub-tab-bar");
  if (subBar) subBar.hidden = tab !== "entries";
  renderRail();
  if (tab === "attempts") {
    renderAttemptsPanel(panel);
    wireTableResizers(panel, "attempts");
    renderSelection();
    return;
  }
  if (tab === "errors") {
    renderErrorsPanel(panel);
    wireTableResizers(panel, "errors");
    renderSelection();
    return;
  }
  renderEntriesPanel(panel);
  wireTableResizers(panel, "entries");
  syncEntriesSubTabs();
  renderSelection();
}

// Persist per-tab column widths once each table is rendered.
export function wireTableResizers(panel, tab) {
  const table = panel ? panel.querySelector("table.request-table") : null;
  if (!table) return;
  const widths = state.tableWidths[tab] || loadTableWidths(tab);
  if (widths) state.tableWidths[tab] = widths;
  applyTableWidths(table, widths);
  attachColumnResizers(table, tab);
}

export function syncEntriesSubTabs() {
  const bar = document.getElementById("entries-sub-tab-bar");
  if (!bar) return;
  const active = (state.entriesGroup || "pool") === "reason" ? "reason" : "pool";
  bar.querySelectorAll(".sub-tab-btn").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.subTab === active);
  });
}

const ENTRY_COLUMNS = [
  { key: "__check", label: "", colClass: "col-check", width: 36 },
  { key: "started_epoch_ms", label: "Time", colClass: "col-time", width: 78 },
  { key: "scope.port", label: "Port", colClass: "col-port", width: 64 },
  { key: "result", label: "Status", colClass: "col-code", width: 78 },
  { key: "meta.provider", label: "Provider · Key", colClass: "col-model", width: 220 },
  { key: "meta.pool", label: "Pool", colClass: "col-pool", width: 110 },
  { key: "usage_total_tokens", label: "Usage", colClass: "col-usage", width: 160 },
  { key: "duration_ms", label: "Duration", colClass: "col-dur", width: 84 },
  { key: "__copy", label: "", colClass: "col-copy", width: 60 },
];

export function renderEntriesPanel(panel) {
  const rows = state.records;
  const fragments = [];
  if (state.errorStatusCode) {
    const originLabel = state.errorOrigin ? ` (${state.errorOrigin})` : "";
    const banner = el("div", "status-bar info", `Filtered by error status ${state.errorStatusCode}${originLabel}. `);
    const clear = el("button", "btn", "Clear filter");
    clear.addEventListener("click", () => {
      state.errorStatusCode = null;
      state.errorOrigin = null;
      state.statusKinds.clear();
      state.page = 1;
      handlers.loadRecords();
    });
    banner.appendChild(clear);
    fragments.push(banner);
  }
  if (!rows.length) {
    fragments.push(el("div", "empty-state", "No requests match these filters."));
    panel.replaceChildren(...fragments);
    return;
  }
  const table = el("table", "request-table");
  const colgroup = el("colgroup");
  ENTRY_COLUMNS.forEach((col) => colgroup.appendChild(el("col", col.colClass)));
  table.appendChild(colgroup);
  const tableHead = document.createElement("thead");
  const head = el("tr");
  ENTRY_COLUMNS.forEach((col) => {
    const th = el("th", col.colClass, col.label);
    if (col.key === "__check") {
      const checkAll = el("input");
      checkAll.type = "checkbox";
      checkAll.id = "check-all";
      checkAll.setAttribute("aria-label", "Select all visible rows");
      checkAll.addEventListener("change", () => {
        const inputs = [...panel.querySelectorAll("#table-body td.col-check input")];
        inputs.forEach((input) => {
          input.checked = checkAll.checked;
          const key = input.closest("tr").dataset.rowKey;
          checkAll.checked ? state.selection.add(key) : state.selection.delete(key);
        });
        renderSelection();
      });
      th.textContent = "";
      th.appendChild(checkAll);
    }
    head.appendChild(th);
  });
  tableHead.appendChild(head);
  table.appendChild(tableHead);
  const body = document.createElement("tbody");
  body.id = "table-body";
  if (state.sortMode === "code") {
    const sorted = [...rows].sort((a, b) => {
      const codeA = statusText(a), codeB = statusText(b);
      const rank = compareCodes(codeA, codeB);
      if (rank !== 0) return rank;
      return (b.started_epoch_ms || 0) - (a.started_epoch_ms || 0);
    });
    const groups = new Map();
    for (const row of sorted) {
      const code = statusText(row);
      if (!groups.has(code)) groups.set(code, []);
      groups.get(code).push(row);
    }
    for (const code of [...groups.keys()].sort(compareCodes)) {
      const groupRows = groups.get(code);
      body.appendChild(groupHeadRow(code, groupRows));
      if (state.openExclude === code) body.appendChild(excludeRowEl(code, groupRows));
      if (state.collapsed.has(code)) continue;
      const excluded = state.excluded[code];
      const shown = excluded ? groupRows.filter((row) => !excluded.has(comboOf(row))) : groupRows;
      for (const row of shown) body.appendChild(requestRow(row));
    }
  } else {
    for (const row of rows) body.appendChild(requestRow(row));
  }
  table.appendChild(body);
  fragments.push(table);
  panel.replaceChildren(...fragments);
  state.tableWidths.entries = loadTableWidths("entries");
  applyTableWidths(table, state.tableWidths.entries);
  attachColumnResizers(table, "entries");
  const checkAll = panel.querySelector("#check-all");
  if (checkAll) {
    const inputs = [...body.querySelectorAll("td.col-check input")];
    checkAll.checked = inputs.length > 0 && inputs.every((input) => input.checked);
    checkAll.indeterminate = inputs.some((input) => input.checked) && !inputs.every((input) => input.checked);
  }
}

export function renderAttemptsPanel(panel) {
  const rows = state.attemptRecords || [];
  if (!rows.length) {
    panel.replaceChildren(el("div", "empty-state", "No failed attempts match these filters."));
    return;
  }
  const table = el("table", "request-table");
  const head = el("tr");
  const columns = [
    { key: "__check", label: "", colClass: "col-check" },
    { key: "status", label: "Status", colClass: "col-code" },
    { key: "scope.port", label: "Port", colClass: "col-port" },
    { key: "meta.pool", label: "Pool", colClass: "col-pool" },
    { key: "meta.route_reason", label: "Reason", colClass: "col-route" },
    { key: "meta.provider", label: "Model", colClass: "col-model" },
    { key: "duration_ms", label: "Duration", colClass: "col-dur" },
    { key: "error", label: "Error", colClass: "col-usage" },
    { key: "switches", label: "Next", colClass: "col-finish" },
    { key: "updated_epoch_ms", label: "When", colClass: "col-time col-time-last" },
    { key: "__copy", label: "", colClass: "col-copy" },
  ];
  const colgroup = el("colgroup");
  columns.forEach((col) => colgroup.appendChild(el("col", col.colClass)));
  table.appendChild(colgroup);
  const trh = el("tr");
  columns.forEach((col) => trh.appendChild(el("th", col.colClass, col.label)));
  const tableHead = document.createElement("thead");
  tableHead.appendChild(trh);
  table.appendChild(tableHead);
  const checkAll = el("input");
  checkAll.type = "checkbox";
  checkAll.id = "check-all";
  checkAll.setAttribute("aria-label", "Select all visible attempts");
  checkAll.addEventListener("change", () => {
    const inputs = [...panel.querySelectorAll("td.col-check input")];
    inputs.forEach((input) => {
      input.checked = checkAll.checked;
      const key = input.closest("tr").dataset.rowKey;
      checkAll.checked ? state.selection.add(key) : state.selection.delete(key);
    });
    renderSelection();
  });
  trh.children[0].textContent = "";
  trh.children[0].appendChild(checkAll);
  const body = document.createElement("tbody");
  rows.forEach((row) => {
    const tr = el("tr");
    tr.dataset.requestKey = row.request_key;
    tr.dataset.rowKey = rowStableKey(row);
    tr.style.cursor = "pointer";
    wireRowAction(tr, () => handlers.openRequestDetail(row));
    const detail = row.meta?.error_category
      ? `${row.meta.error_category}: ${row.meta.error_detail || ""}`.trim()
      : "—";
    const codeCell = el("td", "col-code");
    codeCell.appendChild(el("span", "status-text error", statusText(row)));
    codeCell.title = detail;
    tr.appendChild(checkCell(row));
    tr.appendChild(codeCell);
    tr.appendChild(el("td", "col-port", String(row.scope?.port ?? "—")));
    tr.appendChild(el("td", "col-pool", metaValue(row, "pool")));
    tr.appendChild(el("td", "col-route", metaValue(row, "route_reason")));
    tr.appendChild(el("td", "col-model", `${metaValue(row, "provider")}/${metaValue(row, "model")} · ${metaValue(row, "auth_alias")}`));
    tr.appendChild(el("td", "num mono", fmtMs(row.duration_ms)));
    tr.appendChild(el("td", "mono col-usage", detail));
    tr.appendChild(el("td", "col-finish", row.switches > 0 ? "switched" : "terminal"));
    tr.appendChild(el("td", "mono col-time col-time-last", timeText(row.updated_epoch_ms)));
    tr.appendChild(copyCell(row));
    body.appendChild(tr);
  });
  table.appendChild(body);
  panel.replaceChildren(table);
  state.tableWidths.attempts = loadTableWidths("attempts");
  applyTableWidths(table, state.tableWidths.attempts);
  attachColumnResizers(table, "attempts");
  const inputs = [...panel.querySelectorAll("td.col-check input")];
  checkAll.checked = inputs.length > 0 && inputs.every((input) => input.checked);
  checkAll.indeterminate = inputs.some((input) => input.checked) && !inputs.every((input) => input.checked);
}

export function renderErrorsPanel(panel) {
  const codes = state.errorFacets || [];
  if (!codes.length) {
    panel.replaceChildren(el("div", "empty-state", "No errors match these filters."));
    return;
  }
  const wrapper = el("div");
  const table = el("table", "request-table");
  const columns = [
    { key: "code", label: "Status", colClass: "col-code" },
    { key: "origin", label: "Origin", colClass: "col-origin" },
    { key: "count", label: "Count", colClass: "col-port" },
    { key: "example", label: "Example detail", colClass: "col-usage" },
  ];
  const colgroup = el("colgroup");
  columns.forEach((col) => colgroup.appendChild(el("col", col.colClass)));
  table.appendChild(colgroup);
  const trh = el("tr");
  columns.forEach((col) => trh.appendChild(el("th", col.colClass, col.label)));
  const head = document.createElement("thead");
  head.appendChild(trh);
  table.appendChild(head);
  const body = document.createElement("tbody");
  codes.forEach((item) => {
    const tr = el("tr");
    tr.style.cursor = "pointer";
    tr.title = item.origin
      ? `View Requests filtered by status ${item.code} from the ${item.origin} origin`
      : `View Requests filtered by status ${item.code}`;
    // Drilldown: jump to Entries tab with layer-2 narrowed to errors and
    // the clicked (status, origin) pair, keeping other filters.
    wireRowAction(tr, () => handlers.drilldownErrorStatus(item.code, item.origin));
    const codeCell = el("td", "col-code");
    codeCell.appendChild(el("span", "status-text error", item.code));
    tr.appendChild(codeCell);
    const originCell = el("td", "col-origin");
    originCell.appendChild(handlers.errorOriginBadge(item.origin));
    tr.appendChild(originCell);
    tr.appendChild(el("td", "col-port", String(item.count)));
    tr.appendChild(el("td", "mono", state.errorExamples?.[handlers.errorPairKey(item)] || "—"));
    body.appendChild(tr);
  });
  table.appendChild(body);
  wrapper.appendChild(table);
  panel.replaceChildren(wrapper);
  state.tableWidths.errors = loadTableWidths("errors");
  applyTableWidths(table, state.tableWidths.errors);
  attachColumnResizers(table, "errors");
}

const STATUS_KIND_LABELS = { success: "Success (2xx)", error: "Error (4xx/5xx)", cancelled: "Cancelled (499)", active: "In progress" };

export function renderRail() {
  const stats = state.stats || {};
  if (state.tab !== "attempts" && !state.statusKinds.size) {
    state.kindCounts = {
      success: Number(stats.success_count || 0),
      error: Number(stats.error_count || 0),
      cancelled: Number(stats.cancelled_count || 0),
      active: Number(stats.active_count || 0),
    };
  }
  if (!state.providerSel.size) state.providerCounts = { ...(state.facets.provider_ids || {}) };
  const statuses = document.getElementById("filter-status");
  statuses.parentElement.hidden = state.tab === "attempts";
  checkboxList(statuses,
    Object.keys(STATUS_KIND_LABELS).map((kind) => [STATUS_KIND_LABELS[kind], state.kindCounts[kind] || 0]),
    new Set([...state.statusKinds].map((kind) => STATUS_KIND_LABELS[kind])),
    (label, on) => {
      const kind = Object.keys(STATUS_KIND_LABELS).find((key) => STATUS_KIND_LABELS[key] === label);
      state.statusKinds = new Set(on ? [kind] : []);
      state.errorStatusCode = null;
      state.errorOrigin = null;
      resetSelectionAndPage();
      handlers.loadRecords();
    });
  checkboxList(document.getElementById("filter-provider"),
    Object.entries(state.providerCounts).sort((a, b) => b[1] - a[1]),
    state.providerSel,
    (value, on) => {
      on ? state.providerSel.add(value) : state.providerSel.delete(value);
      resetSelectionAndPage();
      renderSelectionSummary();
      handlers.loadRecords();
    });
  document.querySelectorAll(".filter-clear[data-clear]").forEach((btn) => {
    btn.onclick = () => {
      state[btn.dataset.clear].clear();
      resetSelectionAndPage();
      renderSelectionSummary();
      handlers.loadRecords();
    };
  });
  renderSelectionSummary();
}

export function checkboxList(container, entries, selectedSet, onToggle) {
  if (!container) return;
  container.replaceChildren(...entries.map(([value, count]) => {
    const label = el("label", "filter-item");
    const input = el("input");
    input.type = "checkbox";
    input.checked = selectedSet.has(value);
    input.addEventListener("change", () => onToggle(value, input.checked));
    label.append(input, el("span", null, value), el("span", "n", String(count)));
    return label;
  }));
  if (!entries.length) {
    container.appendChild(el("span", "mono muted tiny", "No values available in this layer"));
  }
}

// ---------- selection & export ----------
const CSV_HEAD = [
  "row_type", "row_key", "time", "port", "status", "endpoint", "provider", "provider_id", "model", "key", "pool",
  "input", "output", "total", "cache_read", "cache_write", "cache_hit_rate", "duration", "request_id", "error_detail",
];
// Upper bound for a filtered export so one click cannot page the whole store.
const MAX_EXPORT_ROWS = 5000;
export function selectedRows() {
  return state.exports;
}
export function exportFields(row) {
  const usage = row.usage || {};
  const normalized = row.usage_normalized || {};
  return [
    rowType(row),
    rowStableKey(row),
    timeText(row.started_epoch_ms),
    String(row.scope?.port ?? "—"),
    statusText(row),
    endpointLabel(row.meta?.endpoint),
    String(row.meta?.provider ?? "—"),
    String(providerIdOf(row) ?? "—"),
    String(row.meta?.model ?? "—"),
    String(row.meta?.auth_alias ?? "—"),
    String(row.meta?.pool ?? "—"),
    fmtCompact(normalized.effective_input_tokens ?? usage.input_tokens ?? 0),
    fmtCompact(normalized.output_tokens ?? usage.output_tokens ?? 0),
    fmtCompact(normalized.reported_total_tokens ?? usage.total_tokens ?? 0),
    fmtCompact(normalized.cache_read_tokens ?? usage.cache_read_input_tokens ?? usage.cached_tokens ?? 0),
    fmtCompact(normalized.cache_write_tokens ?? usage.cache_creation_input_tokens ?? 0),
    normalized.cache_hit_rate_percent != null ? Number(normalized.cache_hit_rate_percent).toFixed(1) : "—",
    fmtMs(row.duration_ms),
    String(row.meta?.request_id || row.request_key || "—"),
    String(row.meta?.error_detail || row.meta?.error_category || "—"),
  ];
}
export function toTSV(rows) {
  return [CSV_HEAD.join("\t"), ...rows.map((row) => exportFields(row).join("\t"))].join("\n");
}
export function toCSV(rows) {
  const esc = (value) => /[",\n]/.test(value) ? `"${value.replace(/"/g, '""')}"` : value;
  return [CSV_HEAD.join(","), ...rows.map((row) => exportFields(row).map(esc).join(","))].join("\n");
}
export function renderSelection() {
  const bar = document.getElementById("selection-bar");
  const { attempts, total } = activePagination();
  const visibleRows = attempts ? state.attemptRecords : state.records;
  state.exports = visibleRows.filter((row) => state.selection.has(rowStableKey(row)));
  // The bar reflects what a selection export would actually contain: the
  // selected rows among the currently loaded records.
  bar.classList.toggle("show", state.exports.length > 0);
  document.getElementById("sel-count").textContent = String(state.exports.length);
  // The top buttons export the whole current filter, not just this page.
  const hasFiltered = total > 0;
  for (const id of ["export-csv-top", "copy-tsv-top"]) document.getElementById(id).disabled = !hasFiltered;
}

/** Page through the current filter (including the rail multi-selects) so an
 *  export is not limited to the visible page. */
export async function fetchFilteredRows() {
  const rows = [];
  let total = 0;
  const attempts = (state.tab || "entries") === "attempts";
  for (let page = 1; ; page += 1) {
    const params = attempts
      ? handlers.applyAttemptViewParams(handlers.buildQueryParams(page))
      : handlers.buildQueryParams(page);
    if (!attempts) params.set("view", "requests");
    const response = await api(`/api/observability/records?${params}`);
    total = Number(response.total || 0);
    const batch = response.records || [];
    rows.push(...batch);
    if (!batch.length || rows.length >= total || rows.length >= MAX_EXPORT_ROWS) break;
  }
  return { rows, total };
}

export async function copyFilteredTSV() {
  try {
    const { rows, total } = await fetchFilteredRows();
    if (!rows.length) {
      showStatus("warn", "No rows match the current filter.");
      return;
    }
    const ok = await copyText(toTSV(rows));
    const detail = rows.length < total
      ? `Copied ${rows.length} of ${total.toLocaleString()} filtered rows (export cap ${MAX_EXPORT_ROWS}).`
      : `Copied ${rows.length} filtered rows to clipboard (TSV, includes request_id / error_detail).`;
    showStatus(ok ? (rows.length < total ? "warn" : "ok") : "err", ok ? detail : "Clipboard unavailable (browser permission denied).");
  } catch (error) {
    showStatus("err", `filtered copy failed: ${error.message}`);
  }
}

export async function exportFilteredCSV() {
  try {
    const { rows, total } = await fetchFilteredRows();
    if (!rows.length) {
      showStatus("warn", "No rows match the current filter.");
      return;
    }
    downloadCSV(rows, (state.tab || "entries") === "attempts" ? "attempts" : "requests");
    showStatus(rows.length < total ? "warn" : "ok", rows.length < total
      ? `Exported ${rows.length} of ${total.toLocaleString()} filtered rows (export cap ${MAX_EXPORT_ROWS}).`
      : `Exported ${rows.length} filtered rows to CSV.`);
  } catch (error) {
    showStatus("err", `filtered export failed: ${error.message}`);
  }
}

export function downloadCSV(rows, view = "requests") {
  const blob = new Blob([toCSV(rows)], { type: "text/csv;charset=utf-8" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = `rcc-${view}-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, "")}.csv`;
  a.click();
  URL.revokeObjectURL(a.href);
}

export async function copyTSV() {
  const rows = selectedRows();
  if (!rows.length) return;
  try {
    const ok = await copyText(toTSV(rows));
    showStatus(ok ? "ok" : "err", ok
      ? `Copied ${rows.length} selected rows to clipboard (TSV, includes request_id / error_detail).`
      : "Clipboard unavailable (browser permission denied).");
  } catch (error) {
    showStatus("err", "Clipboard unavailable (browser permission denied).");
  }
}
export function exportCSV() {
  const rows = selectedRows();
  if (!rows.length) return;
  downloadCSV(rows, (state.tab || "entries") === "attempts" ? "attempts" : "requests");
  showStatus("ok", `Exported ${rows.length} selected rows to CSV.`);
}


export function activePagination() {
  const attempts = (state.tab || "entries") === "attempts";
  return {
    attempts,
    page: attempts ? state.attemptsPage : state.page,
    total: attempts ? state.attemptsTotal : state.total,
  };
}

export function renderPagination() {
  document.getElementById("requests-pagination").hidden = state.tab === "errors";
  const { attempts, page, total } = activePagination();
  const pages = Math.max(1, Math.ceil(total / state.pageSize));
  const info = document.getElementById("page-info");
  if (info) info.textContent = `${attempts ? "attempts " : ""}page ${page} of ${pages} · ${total.toLocaleString()} records`;
  document.getElementById("page-prev").disabled = page <= 1;
  document.getElementById("page-next").disabled = page >= pages;
}


export function renderTabCounts() {
  const counts = { entries: state.total, attempts: state.attemptsTotal, errors: state.errorStatuses };
  const pending = document.getElementById("requests-panel").hidden;
  document.querySelectorAll("#requests-tab-bar .tab-btn").forEach((btn) => {
    const tab = btn.dataset.tab;
    const active = tab === state.tab;
    btn.classList.toggle("active", active);
    btn.setAttribute("aria-pressed", String(active));
    const count = document.getElementById(`tab-count-${tab}`);
    count.hidden = !active || pending;
    count.textContent = counts[tab].toLocaleString();
  });
}

document.getElementById("usage-refresh").addEventListener("click", () => handlers.load());
document.querySelectorAll("[data-usage-view]").forEach((button) => {
  button.addEventListener("click", () => handlers.openUsageView(button.dataset.usageView));
});
document.querySelectorAll("#requests-tab-bar .tab-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.tab = btn.dataset.tab;
    state.selection.clear();
    handlers.loadRecords();
  });
});
document.querySelectorAll("#entries-sub-tab-bar .sub-tab-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    const next = btn.dataset.subTab === "reason" ? "reason" : "pool";
    if (state.entriesGroup === next) return;
    state.entriesGroup = next;
    handlers.renderAll();
  });
});
document.getElementById("calendar-period").addEventListener("change", () => {
  if (document.getElementById("calendar-period").value === "custom") {
    document.getElementById("usage-calendar").open = true;
  }
  resetSelectionAndPage();
  handlers.load();
});
document.getElementById("chart-grain").addEventListener("change", () => handlers.loadStatistics());
document.getElementById("chart-metric").addEventListener("change", () => handlers.renderTimeseries());
["model-filter","endpoint-filter","route-filter","protocol-filter","mode-filter","search-filter"].forEach((id) => {
  const input = document.getElementById(id);
  let timer = null;
  const isSelect = input.tagName === "SELECT";
  input.addEventListener(isSelect ? "change" : "input", () => {
    clearTimeout(timer);
    const apply = () => {
      resetSelectionAndPage();
      handlers.loadRecords();
    };
    if (isSelect) apply();
    else timer = setTimeout(apply, 400);
  });
});
document.getElementById("port-filter").addEventListener("change", () => {
  resetSelectionAndPage();
  handlers.loadRecords();
});
document.getElementById("timezone").addEventListener("change", (event) => {
  const timezone = event.currentTarget.value.trim();
  if (!timezone) event.currentTarget.value = Intl.DateTimeFormat().resolvedOptions().timeZone;
  resetSelectionAndPage();
  handlers.load();
});
document.getElementById("calendar-anchor").addEventListener("change", () => {
  resetSelectionAndPage();
  handlers.load();
});
document.getElementById("clear-selected-provider").addEventListener("click", clearSelectedProvider);
document.getElementById("provider-usage-clear").addEventListener("click", clearSelectedProvider);
document.getElementById("sort-field").addEventListener("change", () => {
  setSortMode(null);
  state.page = 1;
  handlers.loadRecords();
});
document.getElementById("sort-order").addEventListener("change", () => { state.page = 1; handlers.loadRecords(); });

export function renderFacetFilters() {
  renderPortOptions(document.getElementById("port-filter"));
  populateFacetSelect("protocol-filter", state.facets.entry_protocols || {});
  populateFacetSelect("model-filter", state.facets.models || {}, "all models");
  populateFacetSelect("endpoint-filter", state.facets.endpoints || {}, "all endpoints");
}


export function providerIdOf(row) {
  const explicit = row?.meta?.provider_id;
  if (typeof explicit === "string" && explicit.trim()) return explicit.trim();
  return null;
}

export function renderPortOptions(select, selected = select.value) {
  const ports = new Set(state.listenerPorts.map(String));
  if (selected !== "all") ports.add(selected);
  const allPorts = el("option", null, "All ports");
  allPorts.value = "all";
  select.replaceChildren(allPorts, ...[...ports]
    .sort((a, b) => Number(a) - Number(b))
    .map((port) => {
      const option = el("option", null, String(port));
      option.value = String(port);
      return option;
    }));
  select.value = selected;
}

export function selectionButton(label, onClick, subject, pressed = false) {
  const button = el("button", `selection-link${pressed ? " active" : ""}`, String(label ?? "—"));
  button.type = "button";
  button.setAttribute("aria-pressed", String(pressed));
  button.setAttribute("aria-label", `${pressed ? "Clear" : "Filter by"} ${subject} ${label ?? "unknown"}`);
  button.disabled = typeof onClick !== "function";
  button.addEventListener("click", (event) => {
    event.stopPropagation();
    if (typeof onClick === "function") onClick();
  });
  return button;
}

export function selectionCell(label, className, onClick, subject, pressed = false) {
  const td = el("td", className);
  td.appendChild(selectionButton(label, onClick, subject, pressed));
  return td;
}

export function selectPort(port) {
  renderPortOptions(document.getElementById("port-filter"), String(port));
  resetSelectionAndPage();
  handlers.openUsageView("requests");
}

export function selectProvider(providerId) {
  if (providerId == null || providerId === "") return;
  if (state.providerSel.has(providerId)) state.providerSel.delete(providerId);
  else state.providerSel.add(providerId);
  resetSelectionAndPage();
  handlers.renderSelectionSummary();
  handlers.openUsageView("requests");
}

export function clearSelectedProvider() {
  state.providerSel.clear();
  resetSelectionAndPage();
  handlers.renderSelectionSummary();
  handlers.load();
}

export function resetSelectionAndPage() {
  state.page = 1;
  state.attemptsPage = 1;
  state.selection.clear();
}

export function renderSelectionSummary() {
  const providers = [...state.providerSel];
  document.getElementById("selection-summary").hidden = !providers.length;
  document.getElementById("selected-provider-label").textContent = `Provider: ${providers.join(", ")}`;
  document.getElementById("provider-usage-clear").hidden = !providers.length;
}


export function applyAbsoluteTime() {
  const fromValue = document.getElementById("time-from").value;
  const toValue = document.getElementById("time-to").value;
  const from = fromValue ? new Date(fromValue).getTime() : null;
  const to = toValue ? new Date(toValue).getTime() : null;
  state.timeFrom = Number.isFinite(from) ? from : null;
  state.timeTo = Number.isFinite(to) ? to : null;
  resetSelectionAndPage();
  renderTimeHint();
  handlers.load();
}
export function clearAbsoluteTime() {
  document.getElementById("time-from").value = "";
  document.getElementById("time-to").value = "";
  state.timeFrom = null;
  state.timeTo = null;
  resetSelectionAndPage();
  renderTimeHint();
  handlers.load();
}
export function renderTimeHint() {
  const hint = document.getElementById("time-hint");
  if (!hint) return;
  hint.hidden = state.timeFrom == null && state.timeTo == null;
  if (hint.hidden) return;
  const from = state.timeFrom != null ? new Date(state.timeFrom).toLocaleString([], { hour12: false }) : "—";
  const to = state.timeTo != null ? new Date(state.timeTo).toLocaleString([], { hour12: false }) : "—";
  hint.textContent = `Absolute range: ${from} → ${to}. This overrides the selected period.`;
}

export function setSortMode(mode) {
  state.sortMode = mode || "custom";
  document.querySelectorAll("#sort-mode button").forEach((button) => {
    button.setAttribute("aria-pressed", String(button.dataset.mode === state.sortMode));
  });
}
