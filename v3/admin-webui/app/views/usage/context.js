// Shared state and formatting helpers for Usage view submodules.
import { el, fmtCompact } from "../../core.js";

export const handlers = {
  load: null,
  loadRecords: null,
  loadStatistics: null,
  loadCooldown: null,
  renderRequests: null,
  renderStats: null,
  renderTabCounts: null,
  renderFacetFilters: null,
  renderProviderUsage: null,
  renderPagination: null,
  renderSelectionSummary: null,
  renderSelection: null,
  renderAll: null,
  renderStatistics: null,
  renderTimeHint: null,
  openRequestDetail: null,
  openUsageView: null,
  renderDetailCooldown: null,
  startDetailCountdown: null,
  stopDetailCountdown: null,
  selectProvider: null,
  selectPort: null,
  errorOriginBadge: null,
  errorPairKey: null,
  errorOriginRows: null,
  drilldownErrorStatus: null,
  activeRange: null,
  buildQueryParams: null,
  applyAttemptViewParams: null,
};

// Endpoint label: shorten canonical V3 entry paths so exports stay compact
// without losing the protocol identity; non-canonical paths pass through.
export function endpointLabel(endpoint) {
  if (endpoint == null || endpoint === "—") return "—";
  if (endpoint === "/v1/responses") return "responses";
  if (endpoint === "/v1/chat/completions") return "chat";
  if (endpoint === "/v1/messages") return "messages";
  if (endpoint === "/v1beta/models") return "gemini";
  return endpoint;
}

export function statusText(row) {
  if (row.result === "error" || row.result === "failed-attempt") {
    const terminal = row.meta?.observed_error?.chain?.find((node) =>
      node?.node === "V3Error06ClientProjected" && node?.state === "projected"
    )?.code;
    const terminalCode = typeof terminal === "number" ? terminal : Number(terminal);
    if (/^\d+$/.test(String(terminal ?? "")) && terminalCode >= 400 && terminalCode <= 599) {
      return String(terminalCode);
    }

    const errorCode = compactErrorReason(row);
    const categoryCode = /^\d+$/.test(errorCode) ? Number(errorCode) : null;
    if (categoryCode != null && categoryCode >= 400 && categoryCode <= 599) {
      return String(categoryCode);
    }

    const http = row.meta?.provider_status;
    const providerCode = Number(http);
    if (http != null && Number.isInteger(providerCode) && providerCode >= 400 && providerCode <= 599) {
      return String(providerCode);
    }
    if (errorCode === "network") {
      return "network";
    }
    return "unknown";
  }

  const errorCode = compactErrorReason(row);
  if (/^\d+$/.test(errorCode)) {
    return errorCode;
  }
  // A provider failure with no upstream HTTP response renders as its transport
  // identity, never as a fabricated HTTP code.
  if (errorCode === "network") {
    return "network";
  }
  const http = row.meta?.provider_status;
  if (http != null && Number.isFinite(Number(http))) {
    return String(http);
  }
  const fallback = row.result;
  if (fallback) {
    if (fallback === "success") return "200";
    if (fallback === "error") return "5xx";
    if (fallback === "cancelled") return "499";
    return fallback;
  }
  return "—";
}

export function compactErrorReason(row) {
  const ec = row.meta?.error_category;
  if (!ec) return "—";
  const map = {
    provider_http_400: "400",
    provider_http_401: "401",
    provider_http_402: "402",
    provider_http_403: "403",
    provider_http_429: "429",
    provider_http_500: "500",
    provider_http_502: "502",
    provider_http_503: "503",
    provider_http_504: "504",
    target_pool: "exhausted",
    // Provider failures that received no upstream HTTP response keep their
    // transport identity instead of a fabricated HTTP status code.
    provider_transport_error: "network",
    provider_runtime_error: "network",
    provider_response_header_timeout: "network",
    provider_websocket_protocol_error: "network",
    provider_websocket_event_error: "network",
    internal_request_lane: "598",
    v3_debug_failure: "598",
    debug_sink: "598",
    internal_response_lane: "599",
    provider_response_sse_event_invalid: "599",
    provider_response_body_error: "599",
    provider_stream_handoff_runtime_failed: "599",
  };
  return map[ec] || ec;
}
export function compactFinishReason(row) {
  const reason = row.meta?.finish_reason;
  if (!reason || reason === "—") return "—";
  const map = {
    tool_calls: "tool_calls",
    stop: "stop",
    length: "length",
    content_filter: "filter",
    requires_action: "action",
    completed: "done",
    error: "error",
    cancel: "cancel",
    client_disconnected: "client drop",
    provider_http_400: "http_400",
    provider_http_401: "http_401",
    provider_http_402: "http_402",
    provider_http_403: "http_403",
    provider_http_429: "http_429",
    provider_http_500: "http_500",
    provider_http_502: "http_502",
    provider_http_503: "http_503",
    provider_http_504: "http_504",
  };
  return map[reason] || reason;
}

export const state = {
  records: [],
  attemptRecords: [],
  errorFacets: [],
  page: 1,
  pageSize: 100,
  total: 0,
  attemptsTotal: 0,
  attemptsPage: 1,
  errorStatuses: 0,
  errorExamples: {},
  view: "requests",
  tab: "entries",
  entriesGroup: "pool",
  stats: {},
  providerUsage: [],
  providerUsageSummary: {},
  providerUsageRange: null,
  providerUsageCoverage: null,
  statisticsStats: {},
  statisticsFacets: {},
  timeseries: [],
  facets: { ports: {}, providers: {}, models: {}, routes: {}, endpoints: {}, sessions: {}, response_types: {}, entry_protocols: {}, error_status_codes: {} },
  listenerPorts: [],
  errorStatusCode: null,
  // Origin narrows an error drilldown to upstream / local / unknown. It is set
  // together with errorStatusCode by the errors table and cleared with it.
  errorOrigin: null,
  tableWidths: { entries: null, attempts: null, errors: null },
  // Provider choices are ORed. Other filter dimensions intersect them.
  sortMode: "time",
  statusKinds: new Set(),
  providerSel: new Set(),
  excluded: {},
  collapsed: new Set(),
  openExclude: null,
  selection: new Set(),
  kindCounts: {},
  providerCounts: {},
  exports: [],
  // Absolute time range (epoch ms). When either bound is set the request uses
  // range=all so the server cannot overwrite the explicit bounds.
  timeFrom: null,
  timeTo: null,
  // Current cooldown truth, read only from GET /api/observability/cooldown-pool.
  cooldown: null,
  cooldownError: null,
  cooldownFetchedAtMs: 0,
  // SSE live mode. Polling stays the default and resumes when live is off.
  live: false,
  liveCursor: 0,
  liveEvents: 0,
  liveLastEventAtMs: 0,
  liveAbort: null,
  // Error-detail modal payload for the currently open request key.
  detail: null,
  detailKey: null,
  detailRow: null,
  detailTimer: null,
};

export function rowStableKey(row) {
  const attemptIndex = row?.meta?.observed_error?.attempt_index;
  const suffix = row?.result === "failed-attempt" || row?.event_type === "request.provider_attempt_failed"
    ? `|attempt-${attemptIndex ?? row?.attempts ?? "unknown"}`
    : "|request";
  return `${row?.request_key ?? "unknown"}${suffix}`;
}

export function rowType(row) {
  return row?.result === "failed-attempt" || row?.event_type === "request.provider_attempt_failed"
    ? "attempt"
    : "request";
}

export function statusOf(row) {
  const r = row.result;
  if (r === "success") return "success";
  if (r === "error") return "error";
  if (r === "cancelled") return "cancelled";
  if (r === "failed-attempt") return "error";
  return "active";
}
export function usageText(usage) {
  if (!usage) return "—";
  const input = Number(usage.input_tokens ?? 0);
  const output = Number(usage.output_tokens ?? 0);
  const read = Number(usage.cache_read_input_tokens ?? usage.cached_tokens ?? 0);
  const created = Number(usage.cache_creation_input_tokens ?? 0);
  return `${fmtCompact(input)} / ${fmtCompact(output)} · read=${fmtCompact(read)} · created=${fmtCompact(created)}`;
}

export function hitRateText(usage) {
  if (!usage) return "—";
  const input = Number(usage.input_tokens ?? 0);
  const read = Number(usage.cache_read_input_tokens ?? usage.cached_tokens ?? 0);
  return input > 0 ? `${((read / input) * 100).toFixed(1)}%` : "—";
}

export function metaValue(row, key) {
  return row.meta?.[key] ?? "—";
}

export function comboOf(row) {
  const provider = metaValue(row, "provider");
  const model = metaValue(row, "model");
  const key = metaValue(row, "auth_alias");
  return `${provider}/${model} · ${key}`;
}

// Group rank: error codes first (numeric desc), then success, then
// in-flight, cancelled last.
export function groupRank(code) {
  const n = Number(code);
  if (!Number.isFinite(n)) return 2;
  if (n === 499) return 3;
  if (n >= 400) return 0;
  return 1;
}
export function compareCodes(a, b) {
  const ra = groupRank(a), rb = groupRank(b);
  if (ra !== rb) return ra - rb;
  const na = Number(a), nb = Number(b);
  if (ra === 0) return nb - na;
  if (Number.isFinite(na) && Number.isFinite(nb)) return na - nb;
  return a.localeCompare(b);
}

// Per-tab Excel-style column resizing with localStorage persistence so
// each tab keeps its own widths across reloads.
const TABLE_WIDTH_PREFIX = "v3-admin-webui-requests-table";
export function loadTableWidths(tab) {
  try {
    const raw = window.localStorage.getItem(`${TABLE_WIDTH_PREFIX}-${tab}`);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? parsed : null;
  } catch (_error) {
    return null;
  }
}
export function saveTableWidths(tab, widths) {
  try {
    window.localStorage.setItem(`${TABLE_WIDTH_PREFIX}-${tab}`, JSON.stringify(widths));
  } catch (_error) {
    /* storage unavailable; layout still works for the session. */
  }
}
export function applyTableWidths(table, widths) {
  if (!widths || !table) return;
  const colgroup = table.querySelector("colgroup");
  if (!colgroup) return;
  [...colgroup.children].forEach((col) => {
    const cls = [...col.classList].find((token) => token.startsWith("col-"));
    if (cls && typeof widths[cls] === "number" && widths[cls] >= 40) {
      col.style.width = `${widths[cls]}px`;
    }
  });
}
export function attachColumnResizers(table, tab) {
  const colgroup = table.querySelector("colgroup");
  if (!colgroup || table.dataset.resizable === "attached") return;
  table.dataset.resizable = "attached";
  const headRow = table.querySelector("thead tr");
  if (!headRow) return;
  const columns = [...colgroup.children];
  [...headRow.children].forEach((th, index) => {
    const col = columns[index];
    if (!col) return;
    const cls = [...col.classList].find((token) => token.startsWith("col-"));
    if (!cls) return;
    if (th.querySelector(".col-resizer")) return;
    const handle = el("span", "col-resizer");
    handle.setAttribute("aria-hidden", "true");
    th.appendChild(handle);
    // Stop propagation so dragging the handle never triggers the header
    // click handler; preventDefault kills text selection and native DnD.
    handle.addEventListener("pointerdown", (event) => {
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      const startX = event.clientX;
      const startWidth = col.getBoundingClientRect().width || 40;
      let moved = false;
      const onMove = (ev) => {
        moved = true;
        const next = Math.max(40, Math.round(startWidth + (ev.clientX - startX)));
        col.style.width = `${next}px`;
        ev.preventDefault();
      };
      const onUp = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        if (!moved) return;
        const updated = { ...(state.tableWidths[tab] || {}) };
        const finalWidth = Math.round(col.getBoundingClientRect().width || startWidth);
        updated[cls] = finalWidth;
        state.tableWidths[tab] = updated;
        saveTableWidths(tab, updated);
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
    });
    handle.addEventListener("click", (event) => {
      event.stopPropagation();
    });
  });
}

export function setUsageNotice(view, message = "", retry) {
  const notice = document.getElementById(`${view}-notice`);
  notice.classList.toggle("error-summary", Boolean(retry));
  notice.textContent = message;
  if (retry) {
    const button = el("button", "btn", "Retry");
    button.addEventListener("click", retry);
    notice.appendChild(button);
  }
}
