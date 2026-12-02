// Request detail modal, Attempt reselection waterfall, error chain, and ~/.rcc/codex-samples copy.
import { api, badge, copyText, el, fmtCompact, fmtMs, kv, showStatus, timeText } from "../../core.js";
import {
  comboOf, endpointLabel, handlers, hitRateText, state, statusText, usageText,
} from "./context.js";

export function detailGrid(row) {
  const grid = el("div", "detail-grid");
  const usage = row.usage || {};
  const fields = [
    ["request key", row.request_key], ["request id", row.meta?.request_id],
    ["port", row.scope?.port], ["protocol", row.meta?.entry_protocol], ["endpoint", row.meta?.endpoint],
    ["mode", row.meta?.execution_mode], ["transport", row.meta?.transport],
    ["session", row.scope?.session], ["workdir", row.scope?.workdir],
    ["route", row.meta?.route], ["pool", row.meta?.pool],
    ["model", row.meta?.model], ["wire model", row.meta?.wire_model], ["provider", row.meta?.provider],
    ["provider id", row.meta?.provider_id], ["provider type", row.meta?.provider_type],
    ["auth key", row.meta?.auth_alias],
    ["attempts", row.attempts], ["failed attempts", row.failed_attempts], ["switches", row.switches],
    ["provider status", row.meta?.provider_status], ["response status", row.meta?.response_status],
    ["finish reason", row.meta?.finish_reason],
    ["servertool", row.servertool ? "yes" : "no"],
    ["error category", row.meta?.error_category], ["error detail", row.meta?.error_detail],
    ["usage in", usage.input_tokens != null ? Number(usage.input_tokens).toLocaleString() : "—"],
    ["usage out", usage.output_tokens != null ? Number(usage.output_tokens).toLocaleString() : "—"],
    ["usage cache read", usage.cache_read_input_tokens != null ? Number(usage.cache_read_input_tokens).toLocaleString() : (usage.cached_tokens != null ? Number(usage.cached_tokens).toLocaleString() : "—")],
    ["usage cache creation", usage.cache_creation_input_tokens != null ? Number(usage.cache_creation_input_tokens).toLocaleString() : "—"],
    ["usage total", usage.total_tokens != null ? Number(usage.total_tokens).toLocaleString() : "—"],
    ["internal time", row.timing_internal_ms != null ? `${row.timing_internal_ms} ms` : "—"],
    ["external time", row.timing_external_ms != null ? `${row.timing_external_ms} ms` : "—"],
    ["duration", fmtMs(row.duration_ms)],
    ["artifact", row.raw_artifact_ref],
    ["started", timeText(row.started_epoch_ms)], ["updated", timeText(row.updated_epoch_ms)], ["finished", timeText(row.finished_epoch_ms)],
  ];
  for (const [label, value] of fields) {
    const item = el("span");
    item.append(el("strong", null, `${label}: `), document.createTextNode(String(value ?? "—")));
    grid.appendChild(item);
  }
  return grid;
}


// ---------- error-detail modal ----------
// One detail surface per request. It reads GET /api/observability/records/:request_key
// for the immutable per-attempt truth (row, error chain, health action, artifacts) and
// GET /api/observability/cooldown-pool for the *current* cooldown countdown.

const ERROR_CHAIN_STATE_CLASS = {
  raised: "bad",
  observed: "warn",
  cleared: "ok",
  not_reached: "neutral",
};

export function openRequestDetail(row) {
  state.detailKey = row.request_key;
  state.detailRow = row;
  state.detail = null;
  document.getElementById("error-detail-title").textContent = `Request ${row.meta?.request_id || row.request_key}`;
  document.getElementById("error-detail-body").replaceChildren(el("div", "loading", "loading detail…"));
  openDetailModal();
  loadRequestDetail(row);
  handlers.loadCooldown?.();
}

export async function loadRequestDetail(row) {
  try {
    const detail = await api(`/api/observability/records/${encodeURIComponent(row.request_key)}`);
    if (state.detailKey !== row.request_key) return;
    state.detail = detail;
    renderDetailBody();
  } catch (error) {
    if (state.detailKey !== row.request_key) return;
    const body = document.getElementById("error-detail-body");
    body.replaceChildren(
      el("div", "error-summary", `request detail unavailable: ${error.message}`),
      detailGrid(row),
    );
  }
}

export function openDetailModal() {
  const modal = document.getElementById("error-detail-modal");
  const backdrop = document.getElementById("detail-backdrop");
  if (!modal) return;
  modal.hidden = false;
  if (backdrop) backdrop.hidden = false;
  document.getElementById("error-detail-close")?.focus();
  startDetailCountdown();
}

export function closeDetailModal() {
  const modal = document.getElementById("error-detail-modal");
  const backdrop = document.getElementById("detail-backdrop");
  if (!modal || modal.hidden) return;
  modal.hidden = true;
  if (backdrop) backdrop.hidden = true;
  state.detailKey = null;
  state.detail = null;
  state.detailRow = null;
  stopDetailCountdown();
}

export function detailSection(title, hostId) {
  const section = el("div", "detail-section");
  section.appendChild(el("h3", null, title));
  const host = el("div");
  host.id = hostId;
  section.appendChild(host);
  return section;
}

export function renderDetailBody() {
  const body = document.getElementById("error-detail-body");
  const detail = state.detail || {};
  const row = detail.row || state.detailRow;
  if (!body || !row) return;
  const actions = el("div", "modal-actions");
  const copyId = el("button", "btn", "Copy request id");
  copyId.addEventListener("click", async () => {
    const ok = await copyText(row.meta?.request_id || row.request_key);
    showStatus(ok ? "ok" : "err", ok ? "Copied request id." : "Clipboard unavailable (browser permission denied).");
  });
  const copyError = el("button", "btn", "Copy error detail");
  copyError.addEventListener("click", async () => {
    const ok = await copyText(errorDetailText(row, detail));
    showStatus(ok ? "ok" : "err", ok ? "Copied error detail." : "Clipboard unavailable (browser permission denied).");
  });
  const exportFlight = el("button", "btn", "Export flight record");
  const flightReqId = row.meta?.request_id || row.request_key;
  exportFlight.disabled = !flightReqId;
  exportFlight.addEventListener("click", () => {
    if (!flightReqId) return;
    const params = new URLSearchParams({ export: "1" });
    if (row.scope?.port != null) params.set("port", String(row.scope.port));
    window.open(`/api/debug/flight-records/${encodeURIComponent(flightReqId)}?${params}`, "_blank", "noopener");
  });
  actions.append(copyId, copyError, exportFlight);
  body.replaceChildren(
    actions,
    detailGrid(row),
    detailSection("Current cooldown (live pool)", "detail-cooldown-live"),
    detailSection("Error chain (attempt-time snapshot)", "detail-error-chain"),
    detailSection("Health action (attempt-time snapshot)", "detail-health"),
    detailSection("Attempt waterfall", "detail-waterfall"),
    detailSection("Artifacts", "detail-artifacts"),
  );
  renderDetailCooldown();
  renderDetailChain();
  renderDetailHealth();
  renderDetailWaterfall();
  renderDetailArtifacts();
}

export function errorDetailText(row, detail) {
  return JSON.stringify({
    request_key: row.request_key,
    request_id: row.meta?.request_id ?? null,
    status: statusText(row),
    error_class: row.meta?.error_class ?? null,
    error_category: row.meta?.error_category ?? null,
    error_detail: row.meta?.error_detail ?? null,
    observed_error_source: detail?.observed_error_source ?? null,
    error_chain: detail?.error_chain ?? null,
  }, null, 2);
}

export function renderDetailChain() {
  const host = document.getElementById("detail-error-chain");
  if (!host) return;
  const chain = Array.isArray(state.detail?.error_chain) ? state.detail.error_chain : [];
  if (!chain.length) {
    host.replaceChildren(el("div", "loading", "no error chain recorded for this request"));
    return;
  }
  const list = el("div", "timeline");
  for (const node of chain) {
    const nodeState = node?.state || "not_reached";
    const classes = ["timeline-node"];
    if (nodeState !== "not_reached") classes.push(nodeState);
    const item = el("div", classes.join(" "));
    item.appendChild(el("span", "node-id", node?.node || "unknown"));
    const value = el("span");
    value.appendChild(el("span", `badge ${ERROR_CHAIN_STATE_CLASS[nodeState] || "neutral"}`, nodeState));
    value.appendChild(el("span", "mono", node?.code ? ` · ${node.code}` : " · code —"));
    item.appendChild(value);
    list.appendChild(item);
  }
  host.replaceChildren(list);
}

export function renderDetailHealth() {
  const host = document.getElementById("detail-health");
  if (!host) return;
  const detail = state.detail || {};
  const health = detail.health_action || null;
  const rows = [];
  if (!health) {
    rows.push(el("div", "loading", "no typed health action was exposed for this attempt (unknown)"));
  } else {
    rows.push(kv("scope", health.scope ?? "unknown"));
    rows.push(kv("scope target", health.scope_target ?? "—", { mono: true }));
    rows.push(kv("reason", health.reason ?? "unknown"));
    rows.push(kv("duration", health.duration_ms != null ? fmtMs(health.duration_ms) : "unknown"));
    rows.push(kv("retry eligible", health.retry_eligible === true ? "yes" : health.retry_eligible === false ? "no" : "unknown"));
    rows.push(kv("health affecting", health.health_affecting === true ? "yes" : health.health_affecting === false ? "no" : "unknown"));
    rows.push(kv("exhaustion effect", health.exhaustion_effect ?? "unknown"));
  }
  rows.push(kv("observed error source", detail.observed_error_source ?? "—", { mono: true }));
  host.replaceChildren(...rows);
}

export function renderDetailArtifacts() {
  const host = document.getElementById("detail-artifacts");
  if (!host) return;
  const detail = state.detail || {};
  const row = detail.row || state.detailRow || {};
  const artifacts = Array.isArray(detail.artifacts) ? detail.artifacts : [];
  if (!artifacts.length) {
    host.replaceChildren(el("div", "loading", "no artifact files for this request"));
    return;
  }
  const port = row.scope?.port;
  const requestId = row.meta?.request_id;
  host.replaceChildren(...artifacts.map((artifact) => {
    const item = el("div", "artifact-row");
    item.appendChild(el("span", "mono", artifact?.file ?? "unknown"));
    item.appendChild(el("span", "muted", artifact?.size_bytes != null ? `${Number(artifact.size_bytes).toLocaleString()} bytes` : "size unknown"));
    item.appendChild(el("span", "spacer"));
    const open = el("button", "btn", "open artifact");
    open.addEventListener("click", () => openArtifact(port, requestId, artifact?.file));
    item.appendChild(open);
    return item;
  }));
}

export function openArtifact(port, requestId, file) {
  if (port == null || !requestId || !file) {
    showStatus("err", "cannot open artifact: the row is missing port / request id / file");
    return;
  }
  const params = new URLSearchParams();
  params.set("port", String(port));
  params.set("request_id", String(requestId));
  params.set("file", String(file));
  window.open(`/api/observability/artifacts/content?${params}`, "_blank", "noopener");
}

// The row's attempt-time health snapshot is immutable history; current cooldown
// truth comes only from the cooldown pool.
export function cooldownIdentity(row) {
  return {
    providerId: row?.meta?.provider_id ?? row?.meta?.provider ?? null,
    authAlias: row?.meta?.auth_alias ?? null,
    modelId: row?.meta?.model ?? null,
  };
}

export function findCooldownEntry(row) {
  const pool = state.cooldown;
  if (!pool || !Array.isArray(pool.listeners)) return null;
  const identity = cooldownIdentity(row);
  if (!identity.providerId) return null;
  for (const listener of pool.listeners) {
    for (const entry of listener?.entries || []) {
      if (entry?.provider_id !== identity.providerId) continue;
      if ((entry.auth_alias ?? null) !== identity.authAlias) continue;
      if (entry.model_id != null && identity.modelId != null && entry.model_id !== identity.modelId) continue;
      return { listener, entry };
    }
  }
  return null;
}

export function renderDetailCooldown() {
  const host = document.getElementById("detail-cooldown-live");
  if (!host) return;
  const row = state.detail?.row || state.detailRow;
  if (!row) return;
  if (!state.cooldown) {
    host.replaceChildren(el("div", "loading", state.cooldownError
      ? `cooldown pool unavailable: ${state.cooldownError}`
      : "Loading current cooldown…"));
    return;
  }
  const match = findCooldownEntry(row);
  if (!match) {
    host.replaceChildren(kv("state", "no current cooldown entry for this provider/key/model"));
    return;
  }
  const { listener, entry } = match;
  host.replaceChildren(
    kv("state", entry.state ?? "unknown"),
    kv("kind", entry.kind ?? "unknown"),
    kv("listener", `${listener.server_id ?? "unknown"} :${listener.port ?? "—"}`, { mono: true }),
    kv("reason", entry.reason ?? "—"),
    kv("failure count", entry.failure_count != null ? String(entry.failure_count) : "unknown"),
    kv("until", entry.until_ms != null ? new Date(entry.until_ms).toLocaleString([], { hour12: false }) : "unknown"),
    (() => {
      const remaining = el("div", "kv");
      remaining.appendChild(el("span", "kv-key", "remaining"));
      const value = el("span", "kv-value cooldown-remaining", "—");
      value.id = "detail-cooldown-remaining";
      remaining.appendChild(value);
      return remaining;
    })(),
  );
  updateDetailCountdown();
}

export function updateDetailCountdown() {
  const host = document.getElementById("detail-cooldown-remaining");
  if (!host) return;
  const row = state.detail?.row || state.detailRow;
  const match = row ? findCooldownEntry(row) : null;
  if (!match) {
    host.textContent = "—";
    return;
  }
  const base = Number(match.listener?.now_ms);
  const remaining = Number(match.entry?.remaining_ms);
  if (!Number.isFinite(base) || !Number.isFinite(remaining)) {
    host.textContent = "unknown";
    return;
  }
  const left = remaining - (Date.now() - base);
  host.textContent = left > 0 ? `${fmtMs(left)} remaining` : "expired (pool refresh pending)";
}

export function startDetailCountdown() {
  stopDetailCountdown();
  state.detailTimer = setInterval(updateDetailCountdown, 500);
}

export function stopDetailCountdown() {
  if (state.detailTimer) {
    clearInterval(state.detailTimer);
    state.detailTimer = null;
  }
}


export function renderDetailWaterfall() {
  const host = document.getElementById("detail-waterfall");
  if (!host) return;
  const detail = state.detail || {};
  const row = detail.row || state.detailRow || {};
  const attempts = Array.isArray(detail.attempts) && detail.attempts.length
    ? detail.attempts
    : [row];
  const maxMs = Math.max(...attempts.map((a) => Number(a?.duration_ms || a?.latency_ms || 1)), 1);
  const wf = el("div", "attempt-waterfall");
  attempts.forEach((attempt, index) => {
    const item = el("div", "attempt-wf-row");
    const ms = Number(attempt?.duration_ms ?? attempt?.latency_ms ?? 0);
    const st = statusText(attempt || row);
    const tone = attempt?.result === "ok" || st === "200" ? "ok" : attempt?.result === "retrying" ? "warn" : "bad";
    item.appendChild(el("span", "mono", `#${attempt?.attempt_index ?? index + 1} · ${st}`));
    const wrap = el("div", "attempt-wf-bar-wrap");
    const bar = el("div", `attempt-wf-bar ${tone}`);
    bar.style.width = `${Math.max(8, Math.round((ms / maxMs) * 100))}%`;
    wrap.appendChild(bar);
    item.appendChild(wrap);
    item.appendChild(el("span", "muted mono", `${attempt?.meta?.provider ?? attempt?.provider_id ?? attempt?.provider ?? "—"} · ${fmtMs(ms)}`));
    const tags = [];
    if (Array.isArray(attempt?.compat_patches) && attempt.compat_patches.length) {
      tags.push(`self-heal:${attempt.compat_patches.map((p) => p?.path || p).join(",")}`);
    }
    if (attempt?.refresh_replay_outcome) {
      tags.push(`oauth:${attempt.refresh_replay_outcome}`);
    }
    if (Array.isArray(attempt?.routing_transitions) && attempt.routing_transitions.length) {
      tags.push(attempt.routing_transitions.join(" -> "));
    }
    if (tags.length) {
      item.appendChild(el("span", "badge neutral", tags.join(" · ")));
    }
    wf.appendChild(item);
  });
  const sampleRef = row.raw_artifact_ref || (row.meta?.request_id ? `~/.rcc/codex-samples/.../${row.meta.request_id}` : null);
  const nodes = [wf];
  if (sampleRef) {
    const sampleRow = el("div", "sample-copy-row");
    sampleRow.appendChild(el("span", "sample-copy-path", sampleRef));
    const copyBtn = el("button", "btn", "Copy sample path");
    copyBtn.addEventListener("click", async () => {
      const ok = await copyText(sampleRef);
      showStatus(ok ? "ok" : "err", ok ? "Copied sample path." : "Clipboard unavailable.");
    });
    sampleRow.appendChild(copyBtn);
    nodes.push(sampleRow);
  }
  host.replaceChildren(...nodes);
}
