// Runtime cooldown pool panel and manual cooldown actions.
import { api, badge, el, fmtMs, isOpEnabled, opReason, showStatus, timeText } from "../../core.js";
import { handlers, setUsageNotice, state } from "./context.js";

// ---------- cooldown panel ----------
// GET /api/observability/cooldown-pool is the only current provider health /
// cooldown truth. Observability rows only ever carry immutable attempt-time
// snapshots and are never read as current state.

let cooldownQuery;
export async function loadCooldown({ afterAction = false } = {}) {
  if (cooldownQuery && !afterAction) return;
  cooldownQuery?.abort();
  const controller = new AbortController();
  const { signal } = controller;
  cooldownQuery = controller;
  if (!state.cooldown) setUsageNotice("cooldown", "Loading cooldowns…");
  try {
    const cooldown = await api("/api/observability/cooldown-pool", { signal });
    if (signal.aborted) return;
    state.cooldown = cooldown;
    state.cooldownError = null;
    state.cooldownFetchedAtMs = Date.now();
  } catch (error) {
    if (signal.aborted) return;
    state.cooldown = null;
    state.cooldownError = error.message;
  } finally {
    if (cooldownQuery === controller) cooldownQuery = null;
  }
  renderCooldownPanel();
  if (state.detailKey) handlers.renderDetailCooldown();
}

const COOLDOWN_ADD_KINDS = ["auth_key", "probe"];
const COOLDOWN_MANUAL_MAX_MS = 24 * 60 * 60 * 1000;
const COOLDOWN_STATE_BADGE = {
  session_cooldown: "failed",
  auth_key_cooldown: "failed",
  blocked: "warning",
  probing: "warning",
};
let cooldownAddOpen = false;

// The panel host keeps two JS-rendered regions plus the static add form, so the
// operator's half-typed add request survives the 5 s pool refresh.
export function renderCooldownPanel() {
  const head = document.getElementById("cooldown-panel-head");
  const body = document.getElementById("cooldown-panel-body");
  if (!head || !body) return;
  if (state.cooldownError) {
    head.replaceChildren();
    body.replaceChildren();
    setUsageNotice("cooldown", `Could not load cooldowns: ${state.cooldownError}`, loadCooldown);
    syncCooldownAddState();
    return;
  }
  if (!state.cooldown) {
    return;
  }
  setUsageNotice("cooldown");
  const listeners = Array.isArray(state.cooldown.listeners) ? state.cooldown.listeners : [];
  const entryCount = listeners.reduce((n, listener) => n + (Array.isArray(listener.entries) ? listener.entries.length : 0), 0);

  const title = el("h3", "cooldown-head-title",
    `${listeners.length} listener${listeners.length === 1 ? "" : "s"} · ${entryCount} active cooldown ${entryCount === 1 ? "entry" : "entries"}`);
  const addToggle = el("button", "btn", "Add cooldown");
  addToggle.id = "cooldown-add-toggle";
  addToggle.setAttribute("aria-expanded", String(cooldownAddOpen));
  addToggle.setAttribute("aria-controls", "cooldown-add-form");
  addToggle.addEventListener("click", () => toggleCooldownAddForm());
  head.replaceChildren(title, addToggle);

  if (!listeners.length) {
    body.replaceChildren(el("div", "empty-state", "No listener returned a cooldown pool."));
  } else {
    body.replaceChildren(...listeners.map((listener) => renderCooldownListener(listener)));
  }
  body.appendChild(el("div", "muted cooldown-foot", state.cooldownFetchedAtMs ? `pool read at ${timeText(state.cooldownFetchedAtMs)} · refreshes every 5 s` : ""));
  syncCooldownAddForm(listeners);
  syncCooldownAddState();
}

export function syncCooldownAddState() {
  const form = document.getElementById("cooldown-add-form");
  const toggle = document.getElementById("cooldown-add-toggle");
  const poolReady = Boolean(state.cooldown) && !state.cooldownError;
  if (toggle) {
    toggle.disabled = !poolReady;
    toggle.title = poolReady ? "Inject a cooldown for a provider/auth/model" : "the cooldown pool must be readable before an entry can be added";
  }
  if (form) form.hidden = !(cooldownAddOpen && poolReady);
}

export function renderCooldownListener(listener) {
  const rawEntries = Array.isArray(listener.entries) ? listener.entries : [];
  const entries = [...rawEntries].sort((a, b) => {
    const aRem = a.remaining_ms != null ? Number(a.remaining_ms) : Number.POSITIVE_INFINITY;
    const bRem = b.remaining_ms != null ? Number(b.remaining_ms) : Number.POSITIVE_INFINITY;
    if (aRem !== bRem) return aRem - bRem;
    const aStreak = a.failure_streak ?? a.failure_count ?? 0;
    const bStreak = b.failure_streak ?? b.failure_count ?? 0;
    return Number(aStreak) - Number(bStreak);
  });
  const section = el("section", "cooldown-listener");
  const header = el("header", "cooldown-listener-head");
  header.appendChild(el("h4", "cooldown-listener-id", `${listener.server_id ?? "unknown"} :${listener.port ?? "—"}`));
  header.appendChild(el("span", "cooldown-count muted", `${entries.length} ${entries.length === 1 ? "entry" : "entries"}`));
  section.appendChild(header);

  const table = el("table", "cooldown-table");
  const columns = [
    ["Revival", "num col-revival"],
    ["Provider", "col-provider"],
    ["Auth", "col-auth"],
    ["Model", "col-model"],
    ["Kind", "col-kind"],
    ["State", "col-state"],
    ["Remaining", "num col-remaining"],
    ["Streak", "num"],
    ["Reason", "col-reason"],
    ["Actions", "col-actions"],
  ];
  const thead = el("thead");
  const headRow = el("tr");
  for (const [label, cls] of columns) headRow.appendChild(el("th", cls, label));
  thead.appendChild(headRow);
  table.appendChild(thead);

  const tbody = el("tbody");
  if (!entries.length) {
    const row = el("tr");
    const cell = el("td", "muted", "no active cooldown entries");
    cell.colSpan = columns.length;
    row.appendChild(cell);
    tbody.appendChild(row);
  } else {
    entries.forEach((entry, index) => tbody.appendChild(cooldownRow(listener, entry, index + 1)));
  }
  table.appendChild(tbody);
  section.appendChild(table);
  return section;
}

export function cooldownRow(listener, entry, revivalRank = null) {
  const tr = el("tr");
  const rankText = revivalRank != null ? `#${revivalRank}` : "—";
  tr.appendChild(el("td", "num col-revival mono", rankText));
  const providerId = entry.provider_id ?? "unknown";
  const interfaceId = entry.interface_id ?? "default";
  const authAlias = entry.auth_alias || null;
  const modelId = entry.model_id || null;
  const kind = entry.kind ?? "auth_key";
  const identity = { port: Number(listener.port), provider_id: providerId, interface_id: interfaceId, auth_alias: authAlias, model_id: modelId, kind };

  const providerCell = el("td", "col-provider");
  providerCell.appendChild(el("span", "cooldown-provider mono", providerId));
  const secondary = el("span", "cooldown-secondary");
  const secondaryParts = [`interface ${interfaceId}`];
  if (authAlias) secondaryParts.push(`key ${authAlias}`);
  if (modelId) secondaryParts.push(`model ${modelId}`);
  if (entry.reason) secondaryParts.push(entry.reason);
  secondary.textContent = secondaryParts.join(" · ");
  providerCell.appendChild(secondary);
  tr.appendChild(providerCell);
  tr.appendChild(el("td", "col-auth", authAlias ?? "—"));
  tr.appendChild(el("td", "col-model mono", modelId ?? "—"));
  tr.appendChild(el("td", "col-kind mono", kind));
  const stateCell = el("td", "col-state");
  stateCell.appendChild(cooldownBadge(entry.state ?? "unknown"));
  tr.appendChild(stateCell);

  const remainingCell = el("td", "num col-remaining");
  if (entry.remaining_ms != null) {
    const remaining = el("span", "cooldown-remaining", fmtMs(Math.max(0, Number(entry.remaining_ms))));
    remaining.dataset.remainingMs = String(entry.remaining_ms);
    remainingCell.appendChild(remaining);
  } else {
    remainingCell.appendChild(el("span", "muted", "unknown"));
  }
  tr.appendChild(remainingCell);
  const streakValue = entry.failure_streak ?? entry.failure_count;
  tr.appendChild(el("td", "num", streakValue != null ? String(streakValue) : "—"));
  tr.appendChild(el("td", "col-reason", entry.reason ?? "—"));

  const actionsCell = el("td", "col-actions");
  const probeBtn = el("button", "btn cooldown-action", "Enable next trial");
  const diagnosticBtn = el("button", "btn cooldown-action", "Run paid diagnostic…");
  const releaseBtn = el("button", "btn cooldown-action cooldown-release", "Release");
  const probeAllowed = isOpEnabled(entry, "enable_next_trial", kind !== "session");
  if (!probeAllowed) {
    probeBtn.disabled = true;
    probeBtn.title = opReason(entry, "enable_next_trial") || "Recovery trials apply to provider cooldowns";
  }
  const diagnosticAllowed = isOpEnabled(
    entry,
    "paid_diagnostic",
    kind !== "session" && Boolean(authAlias && modelId),
  );
  if (!diagnosticAllowed) {
    diagnosticBtn.disabled = true;
    diagnosticBtn.title =
      opReason(entry, "paid_diagnostic") || "Diagnostics require a provider, interface, key and model";
  }
  const releaseAllowed = isOpEnabled(entry, "release", true);
  if (!releaseAllowed) {
    releaseBtn.disabled = true;
    releaseBtn.title = opReason(entry, "release") || "Release unavailable";
  }
  const buttons = [probeBtn, diagnosticBtn, releaseBtn];
  probeBtn.addEventListener("click", () => manualCooldownProbe(identity, buttons));
  diagnosticBtn.addEventListener("click", () => manualCooldownDiagnostic(identity, buttons));
  releaseBtn.addEventListener("click", () => manualCooldownRelease(identity, buttons));
  actionsCell.append(probeBtn, diagnosticBtn, releaseBtn);
  tr.appendChild(actionsCell);
  return tr;
}

export function cooldownBadge(state) {
  const node = badge(COOLDOWN_STATE_BADGE[state] || "neutral");
  node.textContent = state || "unknown";
  return node;
}

export function cooldownIdentityText({ provider_id, interface_id, auth_alias, model_id }) {
  const parts = [provider_id ?? "unknown"];
  if (interface_id) parts.push(`interface ${interface_id}`);
  if (auth_alias) parts.push(`key ${auth_alias}`);
  if (model_id) parts.push(`model ${model_id}`);
  return parts.join(" · ");
}

// Every action disables its own buttons while in flight, reports the outcome
// through showStatus, and re-reads GET /api/observability/cooldown-pool. No
// optimistic mutation of state.cooldown: the pool stays the only truth.
export async function runCooldownAction(buttons, run, errorPrefix) {
  const disabled = buttons.map((button) => button?.disabled);
  for (const button of buttons) if (button) button.disabled = true;
  try {
    try {
      await run();
    } catch (error) {
      showStatus("err", `${errorPrefix}: ${error.message}`);
    }
    await loadCooldown({ afterAction: true });
  } finally {
    buttons.forEach((button, index) => { if (button) button.disabled = disabled[index]; });
  }
}

// Release is a direct POST: the row already names the exact identity and kind
// being cleared, and the entry stays visible until the pool re-read confirms it
// is gone, so a second modal step would only add a failure mode.
export async function manualCooldownRelease(identity, buttons) {
  const label = cooldownIdentityText(identity);
  await runCooldownAction(buttons, async () => {
    const body = { port: identity.port, provider_id: identity.provider_id, interface_id: identity.interface_id || "default", kind: identity.kind };
    if (identity.auth_alias) body.auth_alias = identity.auth_alias;
    if (identity.model_id) body.model_id = identity.model_id;
    const result = await api("/api/observability/cooldown-pool", { method: "POST", body: JSON.stringify(body) });
    const removed = result?.removed === true ? "removed" : "no matching entry";
    showStatus("ok", `Released ${label}: ${removed}.`);
  }, `release failed for ${label}`);
}

export async function manualCooldownProbe(identity, buttons) {
  const label = cooldownIdentityText(identity);
  await runCooldownAction(buttons, async () => {
    const body = { port: identity.port, provider_id: identity.provider_id, interface_id: identity.interface_id || "default" };
    if (identity.auth_alias) body.auth_alias = identity.auth_alias;
    if (identity.model_id) body.model_id = identity.model_id;
    const result = await api("/api/observability/cooldown-pool/probe", { method: "POST", body: JSON.stringify(body) });
    if (result?.scheduled === false) {
      showStatus("warn", `No pending recovery trial for ${label}.`);
    } else {
      showStatus("ok", `The next eligible request can try ${label} once the cooldown ends.`);
    }
  }, `Could not enable the next trial for ${label}`);
}

export async function manualCooldownDiagnostic(identity, buttons) {
  const label = cooldownIdentityText(identity);
  if (!window.confirm(`Send one upstream diagnostic request for ${label} on port ${identity.port}? The provider may charge for this request. This only observes the result and does not change cooldown or recovery timing.`)) return;
  await runCooldownAction(buttons, async () => {
    const body = {
      port: identity.port,
      provider_id: identity.provider_id,
      interface_id: identity.interface_id || "default",
      auth_alias: identity.auth_alias,
      model_id: identity.model_id,
      allow_paid_diagnostic: true,
    };
    const result = await api("/api/observability/cooldown-pool/probe", { method: "POST", body: JSON.stringify(body) });
    const outcome = result?.diagnostic;
    const messages = {
      succeeded: "The upstream diagnostic succeeded.",
      failed: outcome?.http_status != null ? `The upstream diagnostic failed with HTTP ${outcome.http_status}.` : "The upstream diagnostic failed without an HTTP response.",
      timed_out: "The upstream diagnostic timed out.",
      already_owned: "A diagnostic is already running for this identity. No new request was sent.",
      capacity_unavailable: "Diagnostic capacity is unavailable. No request was sent.",
      owner_unavailable: "The listener could not complete the diagnostic.",
    };
    const message = messages[outcome?.status];
    if (!message) throw new Error("The listener returned no recognized diagnostic outcome");
    showStatus(outcome.status === "succeeded" ? "ok" : "warn", `${label}: ${message} Cooldown and recovery timing are unchanged.`);
  }, `Diagnostic failed for ${label}`);
}

export function toggleCooldownAddForm(force) {
  cooldownAddOpen = force !== undefined ? force : !cooldownAddOpen;
  syncCooldownAddState();
  if (cooldownAddOpen) {
    const providerInput = document.getElementById("cooldown-add-provider");
    if (providerInput) providerInput.focus();
  }
}

export function syncCooldownAddForm(listeners) {
  const portSelect = document.getElementById("cooldown-add-port");
  if (!portSelect) return;
  const selected = portSelect.value;
  portSelect.replaceChildren(...listeners.map((listener) => {
    const option = el("option", null, `${listener.server_id ?? "unknown"} :${listener.port ?? "—"}`);
    option.value = String(listener.port ?? "");
    return option;
  }));
  if ([...portSelect.options].some((option) => option.value === selected)) portSelect.value = selected;
}

// The custom duration input only exists while the operator chose "custom";
// resyncing after a reset keeps the hidden/disabled state honest.
export function syncCooldownAddDuration() {
  const preset = document.getElementById("cooldown-add-preset");
  const customField = document.getElementById("cooldown-add-custom-field");
  const custom = document.getElementById("cooldown-add-custom");
  if (!preset || !customField || !custom) return;
  const usesCustom = preset.value === "custom";
  customField.hidden = !usesCustom;
  custom.disabled = !usesCustom;
}

export function resetCooldownAddForm() {
  const form = document.getElementById("cooldown-add-form");
  if (form) form.reset();
  const errorHost = document.getElementById("cooldown-add-error");
  if (errorHost) errorHost.textContent = "";
  syncCooldownAddDuration();
}

export function initCooldownAddForm() {
  const form = document.getElementById("cooldown-add-form");
  const preset = document.getElementById("cooldown-add-preset");
  const custom = document.getElementById("cooldown-add-custom");
  const cancel = document.getElementById("cooldown-add-cancel");
  if (!form || !preset || !custom || !cancel) return;

  preset.addEventListener("change", syncCooldownAddDuration);
  syncCooldownAddDuration();

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    submitCooldownAdd([
      document.getElementById("cooldown-add-submit"),
      document.getElementById("cooldown-add-cancel"),
    ]);
  });
  cancel.addEventListener("click", () => {
    resetCooldownAddForm();
    toggleCooldownAddForm(false);
  });
}

export async function submitCooldownAdd(buttons) {
  const errorHost = document.getElementById("cooldown-add-error");
  if (!errorHost) return;
  const port = Number(document.getElementById("cooldown-add-port")?.value);
  const provider = (document.getElementById("cooldown-add-provider")?.value || "").trim();
  const interfaceId = (document.getElementById("cooldown-add-interface")?.value || "").trim();
  const auth = (document.getElementById("cooldown-add-auth")?.value || "").trim();
  const model = (document.getElementById("cooldown-add-model")?.value || "").trim();
  const kind = document.getElementById("cooldown-add-kind")?.value || "auth_key";
  const preset = document.getElementById("cooldown-add-preset");
  const custom = document.getElementById("cooldown-add-custom");
  const rawDuration = preset && preset.value === "custom" ? custom?.value : preset?.value;
  const durationMs = Number(rawDuration);

  let invalid = null;
  if (!Number.isFinite(port) || port <= 0) invalid = "choose a listener port";
  else if (!provider) invalid = "provider id is required";
  else if (!interfaceId) invalid = "interface id is required";
  else if (!COOLDOWN_ADD_KINDS.includes(kind)) invalid = "kind must be auth_key or probe";
  else if (!Number.isInteger(durationMs) || durationMs < 1 || durationMs > COOLDOWN_MANUAL_MAX_MS) {
    invalid = `duration must be a whole number of 1..${COOLDOWN_MANUAL_MAX_MS} ms (24 h)`;
  }
  if (invalid) {
    errorHost.textContent = invalid;
    showStatus("err", `add cooldown: ${invalid}`);
    return;
  }

  const body = { port, provider_id: provider, interface_id: interfaceId, kind, duration_ms: durationMs };
  if (auth) body.auth_alias = auth;
  if (model) body.model_id = model;
  const label = cooldownIdentityText(body);

  await runCooldownAction(buttons, async () => {
    const result = await api("/api/observability/cooldown-pool/add", { method: "POST", body: JSON.stringify(body) });
    const until = result?.until_ms ? `, until ${new Date(result.until_ms).toLocaleTimeString([], { hour12: false })}` : "";
    const applied = result?.applied ? ` (${result.applied})` : "";
    showStatus("ok", `Added ${kind} cooldown for ${label}${applied}${until}.`);
    resetCooldownAddForm();
    toggleCooldownAddForm(false);
  }, `add cooldown failed for ${label}`);
}

export function tickCooldowns() {
  const elapsed = state.cooldownFetchedAtMs ? Date.now() - state.cooldownFetchedAtMs : 0;
  document.querySelectorAll("#cooldown-panel .cooldown-remaining").forEach((node) => {
    const base = Number(node.dataset.remainingMs);
    if (!Number.isFinite(base)) return;
    const left = base - elapsed;
    node.textContent = left > 0 ? fmtMs(left) : "expired (pool refresh pending)";
  });
}
