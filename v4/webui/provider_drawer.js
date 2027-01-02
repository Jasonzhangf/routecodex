(() => {
  "use strict";

  window.createProviderDrawer = ({ state, el, fetchJson, loadActiveView }) => {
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

    return {
      openProviderDrawer,
      closeProviderDrawer,
      saveProviderConfig,
      runProviderTest,
    };
  };
})();
