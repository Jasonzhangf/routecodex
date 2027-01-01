(() => {
  "use strict";

  const API_BASE = "/_routecodex/api";
  const STORAGE_THEME = "rccv4_theme";

  const VIEWS = [
    { id: "overview", label: "Overview", endpoint: "/overview", countKey: null },
    { id: "providers", label: "Providers", endpoint: "/providers", countKey: "providers" },
    { id: "routes", label: "Routes", endpoint: "/routes", countKey: "servers" },
    { id: "requests", label: "Requests", endpoint: "/requests", countKey: "events" },
    { id: "ontology", label: "Ontology", endpoint: "/ontology", countKey: "objects" },
  ];

  const HEALTH_BADGE = {
    Healthy: "badge-success",
    Degraded: "badge-warning",
    HalfOpenProbe: "badge-info",
    CoolingDown: "badge-danger",
    Disabled: "badge-neutral",
  };

  const state = {
    view: "overview",
    filter: "",
    autoRefresh: true,
    timer: null,
    data: {},
    counts: {},
    error: null,
    drawer: {
      open: false,
      providerId: null,
      editable: false,
      loading: false,
      saving: false,
      probing: false,
    },
  };

  const el = (tag, attrs = {}, children = []) => {
    const node = document.createElement(tag);
    Object.entries(attrs).forEach(([k, v]) => {
      if (v === null || v === undefined) return;
      if (k === "class") node.className = v;
      else if (k === "text") node.textContent = String(v);
      else node.setAttribute(k, String(v));
    });
    children.forEach((child) => {
      if (child !== null && child !== undefined) {
        node.appendChild(typeof child === "string" ? document.createTextNode(child) : child);
      }
    });
    return node;
  };

  const statusBadgeClass = (code) => {
    if (code >= 200 && code < 300) return "badge-success";
    if (code === 429 || code === 404 || code === 400) return "badge-warning";
    if (code >= 400) return "badge-danger";
    return "badge-neutral";
  };

  const matchesFilter = (value) => {
    if (!state.filter) return true;
    return JSON.stringify(value).toLowerCase().includes(state.filter);
  };

  const fmtTime = (ts) => {
    if (!ts) return "-";
    const d = new Date(ts);
    return Number.isNaN(d.getTime()) ? "-" : d.toTimeString().slice(0, 8);
  };

  const makeTable = (headers, rows, emptyText) => {
    if (!rows.length) return el("div", { class: "empty-state", text: emptyText });
    const thead = el("thead", {}, [
      el("tr", {}, headers.map((h) => el("th", { text: h }))),
    ]);
    const tbody = el("tbody", {}, rows.map((cells) => el("tr", {}, cells.map((c) => c))));
    return el("div", { class: "table-wrap" }, [el("table", {}, [thead, tbody])]);
  };

  const makePanel = (title, meta, body) =>
    el("section", { class: "panel" }, [
      el("div", { class: "panel-head" }, [
        el("h2", { class: "panel-title", text: title }),
        el("span", { class: "panel-meta", text: meta || "" }),
      ]),
      body,
    ]);

  const makeKpi = (label, value) =>
    el("div", { class: "kpi-card" }, [
      el("div", { class: "kpi-label", text: label }),
      el("div", { class: "kpi-value", text: value }),
    ]);

  const renderOverview = (data) => {
    const kpis = el("div", { class: "kpi-grid" }, [
      makeKpi("Generation", data.generation ?? "-"),
      makeKpi("Listeners", (data.servers || []).length),
      makeKpi("Providers", data.provider_count ?? 0),
      makeKpi("In-Flight Slots", data.total_in_flight ?? 0),
      makeKpi("Recent Events", data.recent_event_count ?? 0),
      makeKpi("Uptime (s)", data.uptime_secs ?? 0),
    ]);

    const statusCounts = Object.entries(data.status_counts || {}).sort(([a], [b]) => a.localeCompare(b));
    const statusStrip = statusCounts.length
      ? el("div", { class: "status-bar" }, statusCounts.map(([code, n]) =>
          el("span", { class: `badge ${statusBadgeClass(Number(code))}`, text: `${code}: ${n}` })
        ))
      : el("div", { class: "empty-state", text: "暂无最近请求事件。" });

    const healthCounts = Object.entries(data.health_counts || {}).sort(([a], [b]) => a.localeCompare(b));
    const healthStrip = healthCounts.length
      ? el("div", { class: "status-bar" }, healthCounts.map(([st, n]) =>
          el("span", { class: `badge ${HEALTH_BADGE[st] || "badge-neutral"}`, text: `${st}: ${n}` })
        ))
      : el("div", { class: "empty-state", text: "暂无 Provider 健康状态数据。" });

    const serverRows = (data.servers || []).filter(matchesFilter).map((srv) => [
      el("td", { class: "mono", text: srv.id }),
      el("td", { class: "mono", text: `${srv.bind}:${srv.port}` }),
      el("td", { text: (srv.endpoints || []).join(", ") }),
      el("td", { text: srv.enabled ? "enabled" : "disabled" }),
    ]);

    return [
      kpis,
      makePanel("Provider Health", `${data.provider_count ?? 0} total`, healthStrip),
      makePanel("Recent HTTP Status", `${data.recent_event_count ?? 0} events`, statusStrip),
      makePanel(
        "Listeners",
        `${serverRows.length} shown`,
        makeTable(["Server", "Bind", "Endpoints", "State"], serverRows, "无匹配监听端口。")
      ),
    ];
  };

  const renderProviders = (data) => {
    const list = (data.providers || []).filter(matchesFilter);
    const rows = list.map((p) => {
      const cap = p.concurrency?.max_in_flight ?? "∞";
      const rot = p.account_rotation
        ? `${p.account_rotation.active_size}/${p.account_rotation.member_count} (${Math.round(p.account_rotation.period_ms / 60000)}m)`
        : "-";
      const turnLimits = Object.entries(p.model_turn_limits || {})
        .map(([m, n]) => `${m}:${n}`)
        .join(", ") || "-";
      const cfgBtn = el("button", { type: "button", class: "ctrl-btn ctrl-btn-sm", text: "Config" });
      cfgBtn.addEventListener("click", () => openProviderDrawer(p.id, "config"));
      const testBtn = el("button", { type: "button", class: "ctrl-btn ctrl-btn-sm", text: "Test" });
      testBtn.addEventListener("click", () => openProviderDrawer(p.id, "test"));
      return [
        el("td", { class: "mono", text: p.id }),
        el("td", {}, [el("span", { class: `badge ${HEALTH_BADGE[p.health] || "badge-neutral"}`, text: p.health })]),
        el("td", { class: "mono", text: p.protocol }),
        el("td", { class: "mono", text: `${p.in_flight}/${cap}` }),
        el("td", { class: "mono", text: String(p.auth_entry_count) }),
        el("td", { class: "mono", text: rot }),
        el("td", { class: "mono muted", text: turnLimits }),
        el("td", { class: "mono muted", text: `${p.sse_first_frame_timeout_ms || p.timeout_ms}ms` }),
        el("td", { class: "muted", text: p.compat_profile || "-" }),
        el("td", {}, [el("div", { class: "action-group" }, [cfgBtn, testBtn])]),
      ];
    });
    return [
      makePanel(
        "Providers (Secrets Excluded)",
        `${list.length} shown`,
        makeTable(
          ["Provider", "Health", "Protocol", "Slots", "Keys", "Rotation", "Turn Limit", "1st Frame", "Compat", "Actions"],
          rows,
          "无匹配 Provider。"
        )
      ),
    ];
  };

  const renderRoutes = (data) => {
    const servers = (data.servers || []).filter(matchesFilter);
    if (!servers.length) return [el("div", { class: "empty-state", text: "无匹配路由配置。" })];
    return servers.map((srv) => {
      const poolRows = [];
      (srv.pools || []).forEach((pool) => {
        (pool.tiers || []).forEach((tier, idx) => {
          const members = tier
            .map((m) => `${m.provider}/${m.model}${m.interface ? `@${m.interface}` : ""}(w=${m.weight})`)
            .join(" , ");
          poolRows.push([
            el("td", { class: "mono", text: pool.name }),
            el("td", { class: "mono", text: `T${idx}` }),
            el("td", { class: "mono", text: pool.selection }),
            el("td", { class: "mono muted", text: members }),
          ]);
        });
      });
      return makePanel(
        `${srv.id} (${srv.bind}:${srv.port})`,
        `split=${srv.turn_route_split} models=${(srv.expose_models || []).length}`,
        makeTable(["Pool", "Tier", "Strategy", "Candidates"], poolRows, "该监听无路由池。")
      );
    });
  };

  const renderRequests = (data) => {
    const events = (data.events || []).filter(matchesFilter);
    const rows = events.map((ev) => [
      el("td", { class: "mono muted", text: fmtTime(ev.ts) }),
      el("td", { class: "mono", text: `${ev.port}:${ev.entry_protocol}` }),
      el("td", { class: "mono", text: ev.event }),
      el("td", {}, [el("span", { class: `badge ${statusBadgeClass(ev.status)}`, text: ev.status || "-" })]),
      el("td", { class: "mono", text: `${ev.target_provider}/${ev.target_model}` }),
      el("td", { class: "mono muted", text: ev.project || "-" }),
      el("td", { class: "mono", text: `${ev.latency_ms}ms` }),
      el("td", { class: "mono muted", text: ev.usage_total != null ? `${ev.usage_total}` : "-" }),
      el("td", { class: "mono muted", text: ev.error_hint || ev.finish_reason || "-" }),
    ]);
    return [
      makePanel(
        "Recent Requests (Sanitized Ring)",
        `${events.length} shown`,
        makeTable(
          ["Time", "Entry", "Event", "Status", "Target", "Project", "Latency", "Tokens", "Detail"],
          rows,
          "暂无请求记录。触发代理请求后此处自动更新。"
        )
      ),
    ];
  };

  const renderOntology = (data) => {
    const objects = (data.objects || []).filter(matchesFilter);
    const objRows = objects.map((o) => [
      el("td", { class: "mono", text: o.name || o.id || JSON.stringify(o) }),
      el("td", { class: "mono muted", text: o.initial || "-" }),
      el("td", { class: "mono muted", text: Array.isArray(o.states) ? o.states.join(", ") : "-" }),
    ]);
    const chips = (data.chips || []).filter(matchesFilter);
    const chipWrap = chips.length
      ? el("div", { class: "status-bar chip-list" }, chips.map((c) =>
          el("span", { class: "badge badge-info", text: typeof c === "string" ? c : (c.id || c.name || JSON.stringify(c)) })
        ))
      : el("div", { class: "empty-state", text: "无匹配 Chip。" });
    return [
      makePanel("Ontology Objects", `${objects.length} shown`, makeTable(["Object", "Initial", "States"], objRows, "无匹配对象。")),
      makePanel("Registered Chips", `${chips.length} shown`, chipWrap),
    ];
  };

  const RENDERERS = {
    overview: renderOverview,
    providers: renderProviders,
    routes: renderRoutes,
    requests: renderRequests,
    ontology: renderOntology,
  };

  const renderNav = () => {
    const nav = document.getElementById("nav-list");
    nav.innerHTML = "";
    VIEWS.forEach((v) => {
      const btn = el(
        "button",
        {
          type: "button",
          class: `nav-btn${state.view === v.id ? " is-active" : ""}`,
        },
        [
          el("span", { text: v.label }),
          el("span", { class: "nav-count", text: v.countKey && state.counts[v.countKey] != null ? state.counts[v.countKey] : "" }),
        ]
      );
      btn.addEventListener("click", () => {
        state.view = v.id;
        document.getElementById("app-shell").classList.remove("drawer-open");
        render();
        loadActiveView();
      });
      nav.appendChild(btn);
    });
  };

  const render = () => {
    const viewDef = VIEWS.find((v) => v.id === state.view) || VIEWS[0];
    document.getElementById("view-title").textContent = viewDef.label;
    renderNav();
    const root = document.getElementById("view-root");
    root.innerHTML = "";
    if (state.error) {
      root.appendChild(el("div", { class: "error-banner", text: state.error }));
    }
    const payload = state.data[state.view];
    if (!payload) {
      root.appendChild(el("div", { class: "empty-state", text: "正在加载..." }));
      return;
    }
    const nodes = (RENDERERS[state.view] || renderOverview)(payload);
    nodes.forEach((n) => root.appendChild(n));
  };

  const updateMeta = (overview) => {
    if (!overview) return;
    document.getElementById("brand-gen").textContent = `gen ${overview.generation ?? "-"}`;
    document.getElementById("meta-pid").textContent = overview.supervisor_pid ?? "-";
    document.getElementById("meta-mode").textContent = overview.mode || "read-only";
    state.counts.providers = overview.provider_count;
    state.counts.servers = (overview.servers || []).length;
    state.counts.events = overview.recent_event_count;
  };

  const fetchJson = async (path, options = {}) => {
    const res = await fetch(`${API_BASE}${path}`, { cache: "no-store", ...options });
    const text = await res.text();
    let payload = {};
    try {
      payload = text ? JSON.parse(text) : {};
    } catch {
      payload = { message: text || `HTTP ${res.status}` };
    }
    if (!res.ok) {
      const code = payload.error ? `${payload.error}: ` : "";
      throw new Error(`${code}${payload.message || `HTTP ${res.status}`}`);
    }
    return payload;
  };

  const setSaveBanner = (text, kind) => {
    const banner = document.getElementById("drawer-save-status");
    if (!text) {
      banner.hidden = true;
      banner.textContent = "";
      banner.className = "drawer-banner";
      return;
    }
    banner.hidden = false;
    banner.textContent = text;
    banner.className = `drawer-banner ${kind === "ok" ? "is-ok" : "is-err"}`;
  };

  const renderProbeResult = (res) => {
    const box = document.getElementById("probe-result");
    if (!res) {
      box.hidden = true;
      box.innerHTML = "";
      return;
    }
    box.hidden = false;
    box.innerHTML = "";
    const statusLabel = res.ok ? "OK" : "FAILED";
    const badgeCls = res.ok ? "badge-success" : "badge-danger";
    box.appendChild(
      el("div", { class: "probe-meta-row" }, [
        el("span", { class: `badge ${badgeCls}`, text: statusLabel }),
        el("span", { class: "badge badge-neutral", text: `HTTP ${res.status ?? 0}` }),
        el("span", { class: "muted", text: `${res.latency_ms ?? 0}ms` }),
        el("span", { class: "muted", text: res.protocol || "-" }),
      ])
    );
    if (res.reply_preview) {
      box.appendChild(el("p", { class: "probe-preview", text: `reply: ${res.reply_preview}` }));
    }
    if (res.error_hint) {
      box.appendChild(el("p", { class: "probe-error", text: res.error_hint }));
    }
  };

  const setDrawerVisible = (visible) => {
    state.drawer.open = visible;
    const drawer = document.getElementById("provider-drawer");
    const overlay = document.getElementById("provider-drawer-overlay");
    drawer.classList.toggle("is-open", visible);
    overlay.classList.toggle("is-open", visible);
    drawer.setAttribute("aria-hidden", String(!visible));
    overlay.setAttribute("aria-hidden", String(!visible));
  };

  const closeProviderDrawer = () => {
    setDrawerVisible(false);
    state.drawer.providerId = null;
  };

  const syncDrawerButtons = () => {
    const saveBtn = document.getElementById("provider-save-btn");
    const probeBtn = document.getElementById("probe-run-btn");
    const tomlInput = document.getElementById("provider-toml-input");
    tomlInput.disabled = state.drawer.loading || !state.drawer.editable || state.drawer.saving;
    saveBtn.disabled = state.drawer.loading || !state.drawer.editable || state.drawer.saving;
    saveBtn.textContent = state.drawer.saving ? "Saving..." : "Validate & Save";
    probeBtn.disabled = state.drawer.loading || state.drawer.probing || !state.drawer.providerId;
    probeBtn.textContent = state.drawer.probing ? "Probing..." : "Test Provider";
  };

  const openProviderDrawer = async (providerId, focusMode) => {
    state.drawer.providerId = providerId;
    state.drawer.loading = true;
    state.drawer.editable = false;
    setDrawerVisible(true);
    document.getElementById("drawer-provider-id").textContent = providerId;
    document.getElementById("drawer-provider-meta").textContent = "loading...";
    document.getElementById("drawer-protocol").textContent = "-";
    document.getElementById("drawer-file-name").textContent = "-";
    document.getElementById("provider-toml-input").value = "";
    document.getElementById("probe-model-input").value = "";
    document.getElementById("probe-model-list").innerHTML = "";
    document.getElementById("probe-interface-select").innerHTML = '<option value="">default</option>';
    setSaveBanner("", "");
    renderProbeResult(null);
    syncDrawerButtons();

    try {
      const detail = await fetchJson(`/providers/${encodeURIComponent(providerId)}`);
      if (state.drawer.providerId !== providerId) return;
      const summary = detail.summary || {};
      const models = Array.isArray(summary.models) ? summary.models : [];
      const interfaces = Array.isArray(detail.interfaces) ? detail.interfaces : [];
      document.getElementById("drawer-provider-meta").textContent = `${summary.health || "-"} · slots ${summary.in_flight ?? 0}/${summary.concurrency?.max_in_flight ?? "∞"}`;
      document.getElementById("drawer-protocol").textContent = summary.protocol || "-";
      document.getElementById("drawer-file-name").textContent = detail.file_name || "inline / read-only";
      document.getElementById("drawer-edit-note").textContent = detail.editable
        ? 'Inline api_key values are masked as "***". Leave "***" unchanged to keep the existing secret.'
        : "This provider is not backed by an editable provider/<id>/config.v2.toml file.";

      const modelList = document.getElementById("probe-model-list");
      models.forEach((m) => modelList.appendChild(el("option", { value: m })));
      document.getElementById("probe-model-input").value = models[0] || "";

      const ifaceSelect = document.getElementById("probe-interface-select");
      interfaces.forEach((name) => ifaceSelect.appendChild(el("option", { value: name, text: name })));

      state.drawer.editable = Boolean(detail.editable);
      document.getElementById("provider-toml-input").value = detail.toml || "";
      state.drawer.loading = false;
      syncDrawerButtons();

      if (focusMode === "test") {
        runProviderTest();
      } else {
        document.getElementById("provider-toml-input").focus();
      }
    } catch (err) {
      if (state.drawer.providerId !== providerId) return;
      state.drawer.loading = false;
      document.getElementById("drawer-provider-meta").textContent = "load failed";
      setSaveBanner(`Failed to load provider: ${err.message}`, "err");
      syncDrawerButtons();
    }
  };

  const saveProviderConfig = async () => {
    const providerId = state.drawer.providerId;
    if (!providerId || !state.drawer.editable) return;
    state.drawer.saving = true;
    setSaveBanner("", "");
    syncDrawerButtons();
    try {
      const toml = document.getElementById("provider-toml-input").value;
      const res = await fetchJson(`/providers/${encodeURIComponent(providerId)}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ toml }),
      });
      const backup = res.backup ? ` (backup: ${res.backup})` : "";
      setSaveBanner(`Saved${backup}. Restart required to apply changes.`, "ok");
      loadActiveView();
    } catch (err) {
      setSaveBanner(err.message, "err");
    } finally {
      state.drawer.saving = false;
      syncDrawerButtons();
    }
  };

  const runProviderTest = async () => {
    const providerId = state.drawer.providerId;
    if (!providerId) return;
    state.drawer.probing = true;
    renderProbeResult(null);
    syncDrawerButtons();
    const model = document.getElementById("probe-model-input").value.trim();
    const iface = document.getElementById("probe-interface-select").value.trim();
    const body = {};
    if (model) body.model = model;
    if (iface) body.interface = iface;
    try {
      const res = await fetchJson(`/providers/${encodeURIComponent(providerId)}/test`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      renderProbeResult(res);
    } catch (err) {
      renderProbeResult({ ok: false, status: 0, latency_ms: 0, protocol: "-", error_hint: err.message });
    } finally {
      state.drawer.probing = false;
      syncDrawerButtons();
    }
  };

  const loadActiveView = async () => {
    const viewDef = VIEWS.find((v) => v.id === state.view) || VIEWS[0];
    try {
      const payload = await fetchJson(viewDef.endpoint);
      state.data[state.view] = payload;
      state.error = null;
      if (state.view === "overview") updateMeta(payload);
      if (Array.isArray(payload.objects)) state.counts.objects = payload.objects.length;
      if (Array.isArray(payload.events)) state.counts.events = payload.events.length;
      if (Array.isArray(payload.providers)) state.counts.providers = payload.providers.length;
      document.getElementById("meta-updated").textContent = new Date().toTimeString().slice(0, 8);
    } catch (err) {
      state.error = `API error: ${err.message}`;
    }
    render();
  };

  const applyTheme = (theme) => {
    const next = theme === "light" ? "light" : "dark";
    document.documentElement.setAttribute("data-theme", next);
    document.getElementById("theme-btn").textContent = next === "light" ? "Dark" : "Light";
    localStorage.setItem(STORAGE_THEME, next);
  };

  const syncAutoTimer = () => {
    if (state.timer) clearInterval(state.timer);
    state.timer = state.autoRefresh ? setInterval(loadActiveView, 5000) : null;
  };

  document.getElementById("search-input").addEventListener("input", (e) => {
    state.filter = e.target.value.trim().toLowerCase();
    render();
  });
  document.getElementById("refresh-btn").addEventListener("click", loadActiveView);
  document.getElementById("auto-btn").addEventListener("click", (e) => {
    state.autoRefresh = !state.autoRefresh;
    e.currentTarget.setAttribute("aria-pressed", String(state.autoRefresh));
    e.currentTarget.textContent = state.autoRefresh ? "Auto 5s" : "Manual";
    syncAutoTimer();
  });
  document.getElementById("theme-btn").addEventListener("click", () => {
    const cur = document.documentElement.getAttribute("data-theme");
    applyTheme(cur === "light" ? "dark" : "light");
  });
  document.getElementById("menu-btn").addEventListener("click", () => {
    document.getElementById("app-shell").classList.toggle("drawer-open");
  });
  document.getElementById("drawer-backdrop").addEventListener("click", () => {
    document.getElementById("app-shell").classList.remove("drawer-open");
  });
  document.getElementById("drawer-close-btn").addEventListener("click", closeProviderDrawer);
  document.getElementById("provider-drawer-overlay").addEventListener("click", closeProviderDrawer);
  document.getElementById("provider-save-btn").addEventListener("click", saveProviderConfig);
  document.getElementById("probe-run-btn").addEventListener("click", runProviderTest);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && state.drawer.open) closeProviderDrawer();
  });

  applyTheme(localStorage.getItem(STORAGE_THEME) || "dark");
  render();
  loadActiveView();
  syncAutoTimer();
})();
