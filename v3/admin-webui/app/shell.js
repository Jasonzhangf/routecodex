// RCC V3 Admin WebUI — sidebar shell, mobile bottom bar, Global Pulse, theme & Cmd+K.
// feature_id: v3.admin_observability_aggregation (v3/admin-webui/app/shell.js)

import { api, el, reload, setAdminToken, showStatus } from "./core.js";

const NAV_ITEMS = [
  ["/", "dashboard", "Dashboard", "Monitoring overview for ports, providers and traffic"],
  ["/requests.html", "usage", "Usage", "Request records, tokens, cache hit rate and errors"],
  ["/providers.html", "providers", "Providers", "Provider inventory, health and references"],
  ["/routes.html", "routes", "Routes", "Routing tiers, pools and weights"],
  ["/deploy.html", "deploy", "Deploy", "Environment, doctor self-check and runtime lifecycle"],
];

let adminSessionPromise = null;
let pulseTimer = null;

/**
 * Fetch the local admin token once and hand it to core.js, which owns token storage and
 * attaches the header to every `api()` call. shell.js owns fetching; core.js owns storage.
 * Rejects explicitly when the token cannot be provisioned (the server then fails closed).
 */
export function ensureAdminSession() {
  if (!adminSessionPromise) {
    adminSessionPromise = fetch("/api/admin/session", { headers: { Accept: "application/json" } })
      .then(async (response) => {
        const text = await response.text();
        let body = null;
        try {
          body = text ? JSON.parse(text) : null;
        } catch {
          body = null;
        }
        if (!response.ok) {
          throw new Error(body?.error || `admin session unavailable (${response.status})`);
        }
        const token = body?.token || null;
        setAdminToken(token);
        return token;
      })
      .catch((error) => {
        adminSessionPromise = null;
        throw error;
      });
  }
  return adminSessionPromise;
}

/** Mutating fetches must run after the token is available. */
export async function requireAdminSession() {
  const token = await ensureAdminSession();
  if (!token) throw new Error("admin session returned no token");
  return token;
}

function getSavedTheme() {
  try {
    return localStorage.getItem("rcc-theme") === "light" ? "light" : "dark";
  } catch {
    return "dark";
  }
}

export function applyTheme(theme) {
  const resolved = theme === "light" ? "light" : "dark";
  if (resolved === "light") {
    document.documentElement.setAttribute("data-theme", "light");
  } else {
    document.documentElement.removeAttribute("data-theme");
  }
  try {
    localStorage.setItem("rcc-theme", resolved);
  } catch {}
  const btn = document.getElementById("theme-toggle-btn");
  if (btn) {
    btn.textContent = resolved === "light" ? "Dark" : "Light";
    btn.setAttribute("aria-pressed", String(resolved === "light"));
  }
}

function toggleTheme() {
  const next = getSavedTheme() === "light" ? "dark" : "light";
  applyTheme(next);
}

function ensureReloadConfirmDialog() {
  let dialog = document.getElementById("reload-confirm-dialog");
  if (dialog) return dialog;
  dialog = document.createElement("dialog");
  dialog.id = "reload-confirm-dialog";
  dialog.className = "reload-confirm-dialog";
  dialog.setAttribute("aria-labelledby", "reload-confirm-title");

  const shell = el("form", "reload-confirm-shell");
  shell.method = "dialog";
  const title = el("h2", null, "Reload runtime configuration?");
  title.id = "reload-confirm-title";
  const desc = el(
    "p",
    "muted",
    "This applies the saved ~/.rcc/config.toml changes to active listeners without restarting the process.",
  );
  const actions = el("div", "actions");
  const cancelBtn = el("button", "btn", "Cancel");
  cancelBtn.value = "cancel";
  const confirmBtn = el("button", "btn primary", "Confirm reload");
  confirmBtn.id = "reload-confirm-accept";
  confirmBtn.value = "confirm";
  actions.append(cancelBtn, confirmBtn);
  shell.append(title, desc, actions);
  dialog.appendChild(shell);
  document.body.appendChild(dialog);
  dialog.addEventListener("close", () => {
    if (dialog.returnValue === "confirm") {
      reload();
    }
  });
  return dialog;
}

export function requestReloadWithConfirm() {
  const dialog = ensureReloadConfirmDialog();
  if (typeof dialog.showModal === "function") {
    dialog.showModal();
  } else {
    reload();
  }
}

function ensureCmdkDialog() {
  let dialog = document.getElementById("cmdk-dialog");
  if (dialog) return dialog;
  dialog = document.createElement("dialog");
  dialog.id = "cmdk-dialog";
  dialog.className = "cmdk-dialog";
  dialog.setAttribute("aria-label", "Quick jump");

  const shell = el("div", "cmdk-shell");
  const input = el("input", "cmdk-input");
  input.id = "cmdk-input";
  input.type = "search";
  input.placeholder = "Jump to page or action (Dashboard, Usage, Providers, Routes, Deploy)…";
  input.autocomplete = "off";

  const list = el("div", "cmdk-list");
  list.id = "cmdk-list";
  const entries = [
    ...NAV_ITEMS.map(([href, , label, desc]) => ({
      label,
      desc,
      run: () => {
        window.location.href = href;
      },
    })),
    {
      label: "Toggle Dark / Light Theme",
      desc: "Switch between dark console and light mode",
      run: () => {
        toggleTheme();
        dialog.close();
      },
    },
    {
      label: "Reload Runtime Config",
      desc: "Open reload confirmation guardrail",
      run: () => {
        dialog.close();
        requestReloadWithConfirm();
      },
    },
  ];

  function renderItems(query) {
    const q = String(query || "").trim().toLowerCase();
    list.replaceChildren();
    const filtered = q
      ? entries.filter((item) => item.label.toLowerCase().includes(q) || item.desc.toLowerCase().includes(q))
      : entries;
    for (const item of filtered) {
      const btn = el("button", "cmdk-item");
      btn.appendChild(el("span", null, item.label));
      btn.appendChild(el("span", "cmdk-item-desc", item.desc));
      btn.addEventListener("click", item.run);
      list.appendChild(btn);
    }
  }

  input.addEventListener("input", () => renderItems(input.value));
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      const first = list.querySelector(".cmdk-item");
      if (first) {
        event.preventDefault();
        first.click();
      }
    }
  });
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog) dialog.close();
  });

  renderItems("");
  shell.append(input, list);
  dialog.appendChild(shell);
  document.body.appendChild(dialog);
  return dialog;
}

export function openCmdk() {
  const dialog = ensureCmdkDialog();
  const input = document.getElementById("cmdk-input");
  if (input) input.value = "";
  if (typeof dialog.showModal === "function") {
    dialog.showModal();
    input?.focus();
  }
}

function ensureGlobalPulseBar() {
  const shellEl = document.querySelector(".shell");
  if (!shellEl || document.getElementById("global-pulse")) return;
  const bar = el("div", "global-pulse");
  bar.id = "global-pulse";
  bar.setAttribute("role", "region");
  bar.setAttribute("aria-label", "Global runtime pulse");

  const metrics = el("div", "global-pulse-metrics");
  metrics.id = "global-pulse-metrics";
  const runtimePill = el("span", "pulse-item");
  runtimePill.id = "pulse-runtime";
  runtimePill.append(el("span", "pulse-dot"), el("span", null, "Runtime: checking…"));
  const portsPill = el("span", "pulse-item");
  portsPill.id = "pulse-ports";
  portsPill.textContent = "Ports: —";
  const cooldownPill = el("span", "pulse-item");
  cooldownPill.id = "pulse-cooldowns";
  cooldownPill.textContent = "Cooldowns: —";
  metrics.append(runtimePill, portsPill, cooldownPill);

  const actions = el("div", "global-pulse-actions");
  const cmdkBtn = el("button", "btn cmdk-trigger", "Quick jump ");
  cmdkBtn.id = "cmdk-trigger-btn";
  cmdkBtn.appendChild(el("span", "kbd-chip", "⌘K"));
  cmdkBtn.addEventListener("click", openCmdk);

  const themeBtn = el("button", "btn cmdk-trigger", getSavedTheme() === "light" ? "Dark" : "Light");
  themeBtn.id = "theme-toggle-btn";
  themeBtn.setAttribute("aria-label", "Toggle color theme");
  themeBtn.addEventListener("click", toggleTheme);

  actions.append(cmdkBtn, themeBtn);
  bar.append(metrics, actions);
  shellEl.insertBefore(bar, shellEl.firstChild);
}

export async function refreshGlobalPulse() {
  if (!document.getElementById("global-pulse")) return;
  try {
    const [overview, cooldowns] = await Promise.all([
      api("/api/overview").catch(() => null),
      api("/api/observability/cooldown-pool").catch(() => null),
    ]);
    const runtimeEl = document.getElementById("pulse-runtime");
    const portsEl = document.getElementById("pulse-ports");
    const cdEl = document.getElementById("pulse-cooldowns");
    if (overview && runtimeEl && portsEl) {
      const state = overview.runtime?.managed_instance?.state || "unknown";
      const healthy = (overview.runtime?.ports || []).filter((p) => p.healthy).length;
      const total = (overview.runtime?.ports || []).length;
      const dotClass = state === "running" && healthy === total ? "ok" : healthy > 0 ? "warn" : "bad";
      runtimeEl.replaceChildren(el("span", `pulse-dot ${dotClass}`), el("span", null, `Runtime: ${state}`));
      portsEl.textContent = `Ports: ${healthy}/${total} healthy`;
    }
    if (cooldowns && cdEl) {
      const listeners = Array.isArray(cooldowns.listeners) ? cooldowns.listeners : [];
      const activeCount = listeners.reduce(
        (sum, listener) => sum + (Array.isArray(listener.entries) ? listener.entries.length : 0),
        0,
      );
      cdEl.textContent = activeCount > 0 ? `Cooldowns: ${activeCount} active` : "Cooldowns: 0";
      cdEl.className = activeCount > 0 ? "pulse-item warn" : "pulse-item";
    }
  } catch {
    // Non-blocking advisory pulse
  }
}

function ensureMobileTabBar(active) {
  if (document.getElementById("mobile-tab-bar") || !document.body) return;
  const nav = el("nav", "mobile-tab-bar");
  nav.id = "mobile-tab-bar";
  nav.setAttribute("aria-label", "Mobile Primary");
  for (const [href, key, label] of NAV_ITEMS) {
    const link = el("a", key === active ? "mobile-tab active" : "mobile-tab", label);
    link.href = href;
    if (key === active) link.setAttribute("aria-current", "page");
    nav.appendChild(link);
  }
  document.body.appendChild(nav);
}

// Inject the sidebar, mobile bottom bar, Global Pulse, page header actions and status bar scaffold.
export function initShell(active, { title, subtitle } = {}) {
  applyTheme(getSavedTheme());
  const sidebar = document.getElementById("sidebar");
  if (sidebar && !sidebar.childElementCount) {
    const brand = el("div", "brand");
    brand.appendChild(document.createTextNode("Route"));
    brand.appendChild(el("span", "accent", "Codex"));
    sidebar.appendChild(brand);
    const nav = el("nav");
    nav.setAttribute("aria-label", "Primary");
    for (const [href, key, label] of NAV_ITEMS) {
      const link = el("a", key === active ? "active" : null, label);
      link.href = href;
      if (key === active) link.setAttribute("aria-current", "page");
      nav.appendChild(link);
    }
    sidebar.appendChild(nav);
    const footer = el("div", "sidebar-foot");
    const version = el("span", "muted tiny", "V3 admin");
    footer.appendChild(version);
    sidebar.appendChild(footer);
  }
  ensureMobileTabBar(active);
  ensureGlobalPulseBar();
  const heading = document.getElementById("page-title");
  if (heading && title) heading.textContent = title;
  const sub = document.getElementById("page-sub");
  if (sub && subtitle) sub.textContent = subtitle;
  document.getElementById("reload-btn")?.addEventListener("click", requestReloadWithConfirm);
  document.documentElement.classList.add("ambient");

  if (!document.documentElement.dataset.cmdkWired) {
    document.documentElement.dataset.cmdkWired = "1";
    document.addEventListener("keydown", (event) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        openCmdk();
      }
    });
  }

  ensureAdminSession().catch((error) => {
    showStatus("warn", `local admin token unavailable: ${error.message}; mutating actions are disabled`);
  });

  refreshGlobalPulse();
  if (!pulseTimer && typeof setInterval === "function") {
    pulseTimer = setInterval(() => {
      if (!document.hidden) refreshGlobalPulse();
    }, 15000);
  }
}
