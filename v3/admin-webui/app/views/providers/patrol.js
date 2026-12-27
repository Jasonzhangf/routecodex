// Providers patrol plan editor and result history.
import { api, badge, el, fmtMs, isOpEnabled, opReason, showStatus } from "../../core.js";
import { confirmDialog, createField, createForm, validators } from "../../form.js";
import { describeApiError } from "../provider-models.js";
import { state } from "./context.js";

// ---------------------------------------------------------------------------
// patrol
// ---------------------------------------------------------------------------

export function renderPatrolProviderOptions() {
  const select = document.getElementById("patrol-provider");
  if (!select) return;
  const current = state.patrolProvider || select.value;
  select.innerHTML = "";
  for (const provider of state.providers) {
    const option = el("option", null, provider.id);
    option.value = provider.id;
    select.appendChild(option);
  }
  if (current && state.providers.some((provider) => provider.id === current)) {
    select.value = current;
  }
  if (!state.patrolProvider && state.providers.length) state.patrolProvider = select.value;
  if (state.patrolProvider) loadPatrol();
}

export function selectPatrolProvider(id) {
  if (state.patrolProvider !== id) {
    state.patrolDirty = false;
    state.patrolEditorProvider = null;
  }
  state.patrolProvider = id;
  const select = document.getElementById("patrol-provider");
  if (select) select.value = id;
  document.getElementById("patrol-panel").hidden = false;
  loadPatrol();
}

let patrolLoadSeq = 0;

export async function loadPatrol() {
  const id = state.patrolProvider;
  const planHost = document.getElementById("patrol-plan");
  const historyHost = document.getElementById("patrol-history");
  const statusHost = document.getElementById("patrol-status");
  if (!id || !planHost) return;
  const seq = ++patrolLoadSeq;
  try {
    const [planPayload, results, status] = await Promise.all([
      api(`/api/providers/${encodeURIComponent(id)}/patrol`),
      api(`/api/providers/${encodeURIComponent(id)}/patrol/results`),
      api("/api/providers/patrol/status"),
    ]);
    // A newer load, including the read after a save, owns the panel.
    if (seq !== patrolLoadSeq) return;
    const plan = planPayload.plan;
    const renderRows = (host) => {
      host.innerHTML = "";
      host.appendChild(resultRow("provider", id));
      host.appendChild(resultRow("stored plan", String(planPayload.stored)));
      host.appendChild(resultRow("enabled", String(plan.enabled)));
      host.appendChild(resultRow("interval_secs", String(plan.interval_secs)));
      host.appendChild(resultRow("stages", (plan.stages || []).join(", ")));
      host.appendChild(resultRow("last run", planPayload.last_run_epoch_ms ? new Date(planPayload.last_run_epoch_ms).toLocaleString() : "never"));
    };
    // While the editor is dirty, refresh only the read-only plan truth. The
    // editor DOM keeps the draft values and the focused control untouched.
    const readOnly = state.patrolDirty && state.patrolEditorProvider === id
      ? planHost.querySelector(".patrol-readonly")
      : null;
    const existingEditor = readOnly ? planHost.querySelector(".patrol-editor") : null;
    if (readOnly && existingEditor) {
      renderRows(readOnly);
    } else {
      const epoch = ++state.patrolEditorEpoch;
      let draftVersion = 0;
      planHost.innerHTML = "";
      const readOnlyHost = el("div", "patrol-readonly");
      renderRows(readOnlyHost);
      planHost.appendChild(readOnlyHost);
      const patrolMetadata = planPayload.patrol_metadata || {};
      const probeStages = (planPayload.probe_metadata?.stages || []).map((stage) => stage.id);
      const defaultInterval = patrolMetadata.default_interval_secs;
      const intervalMin = patrolMetadata.min_interval_secs;
      const enabledBox = el("input");
      enabledBox.type = "checkbox";
      enabledBox.checked = Boolean(plan.enabled);
      const intervalInput = el("input");
      intervalInput.type = "number";
      intervalInput.min = String(intervalMin);
      intervalInput.value = String(plan.interval_secs || defaultInterval);
      const stageBoxes = probeStages.map((stage) => {
        const box = el("input");
        box.type = "checkbox";
        box.value = stage;
        box.checked = (plan.stages || []).includes(stage);
        return box;
      });
      const editor = el("div", "actions patrol-editor");
      const enabledLabel = el("label", "hint");
      enabledLabel.appendChild(enabledBox);
      enabledLabel.appendChild(document.createTextNode(" enabled"));
      const intervalLabel = el("label", "hint");
      intervalLabel.appendChild(document.createTextNode("interval (s) "));
      intervalLabel.appendChild(intervalInput);
      editor.appendChild(enabledLabel);
      editor.appendChild(intervalLabel);
      probeStages.forEach((stage, index) => {
        const label = el("label", "hint");
        label.appendChild(stageBoxes[index]);
        label.appendChild(document.createTextNode(` ${stage}`));
        editor.appendChild(label);
      });
      const markDirty = () => {
        state.patrolDirty = true;
        draftVersion += 1;
      };
      enabledBox.addEventListener("change", markDirty);
      intervalInput.addEventListener("input", markDirty);
      intervalInput.addEventListener("change", markDirty);
      for (const box of stageBoxes) box.addEventListener("change", markDirty);
      const setAvailability = (button, op, fallback) => {
        const enabled = isOpEnabled(planPayload, op, fallback);
        button.disabled = !enabled;
        button.title = enabled ? "" : opReason(planPayload, op) || `${op} unavailable`;
      };
      const save = el("button", "btn primary", "Save plan");
      setAvailability(save, "save", true);
      save.addEventListener("click", async () => {
        if (!isOpEnabled(planPayload, "save", true)) return;
        save.disabled = true;
        const savedDraftVersion = draftVersion;
        try {
          await api(`/api/providers/${encodeURIComponent(id)}/patrol`, {
            method: "PUT",
            body: JSON.stringify({
              enabled: enabledBox.checked,
              interval_secs: Number(intervalInput.value || 0),
              stages: stageBoxes.filter((box) => box.checked).map((box) => box.value),
            }),
          });
          showStatus("ok", `patrol plan saved for ${id}`);
          // Only the editor that started this save may adopt the saved truth.
          // A switch to another provider, or a newer edit made while the PUT
          // was in flight, keeps its own draft untouched.
          if (state.patrolEditorProvider === id && state.patrolEditorEpoch === epoch && draftVersion === savedDraftVersion) {
            state.patrolDirty = false;
            state.patrolEditorProvider = null;
            loadPatrol();
          }
        } catch (error) {
          showStatus("err", `patrol plan rejected: ${error.message}`);
        } finally {
          setAvailability(save, "save", true);
        }
      });
      const remove = el("button", "btn", "Delete plan");
      setAvailability(remove, "delete", true);
      remove.addEventListener("click", async () => {
        if (!isOpEnabled(planPayload, "delete", true)) return;
        const removedDraftVersion = draftVersion;
        remove.disabled = true;
        try {
          await api(`/api/providers/${encodeURIComponent(id)}/patrol`, { method: "DELETE" });
          showStatus("ok", `patrol plan removed for ${id}`);
          if (state.patrolEditorProvider === id && state.patrolEditorEpoch === epoch && draftVersion === removedDraftVersion) {
            state.patrolDirty = false;
            state.patrolEditorProvider = null;
            loadPatrol();
          }
        } catch (error) {
          showStatus("err", `patrol plan delete failed: ${error.message}`);
        } finally {
          setAvailability(remove, "delete", true);
        }
      });
      const runNow = el("button", "btn", "Run now");
      setAvailability(runNow, "run", true);
      runNow.addEventListener("click", async () => {
        if (!isOpEnabled(planPayload, "run", true)) return;
        runNow.disabled = true;
        try {
          const result = await api(`/api/providers/${encodeURIComponent(id)}/patrol/run`, { method: "POST" });
          showStatus(result.ok ? "ok" : "err", `patrol ${result.ok ? "passed" : "failed"} (${(result.result?.stages || []).length} stage(s))`);
          loadPatrol();
        } catch (error) {
          showStatus("err", `patrol run failed: ${error.message}`);
        } finally {
          setAvailability(runNow, "run", true);
        }
      });
      editor.appendChild(save);
      editor.appendChild(remove);
      editor.appendChild(runNow);
      planHost.appendChild(editor);
      planHost.appendChild(el("div", "hint", "Patrol results are advisory diagnostics. They never mutate runtime provider health."));
      state.patrolEditorProvider = id;
      state.patrolDirty = false;
    }

    statusHost.textContent = `${status.plan_count} plan(s), ${status.enabled_count} enabled · next tick ${status.next_tick_ms} ms · history ${status.results_path}`;

    historyHost.innerHTML = "";
    if (!results.results.length) {
      historyHost.appendChild(el("div", "loading", "no patrol results recorded yet"));
    } else {
      const table = el("table");
      const head = el("thead");
      const headRow = el("tr");
      for (const label of ["Started", "Trigger", "Result", "Duration", "Stages"]) headRow.appendChild(el("th", null, label));
      head.appendChild(headRow);
      table.appendChild(head);
      const body = el("tbody");
      for (const result of results.results) {
        const row = el("tr");
        row.appendChild(el("td", null, new Date(result.started_at_epoch_ms).toLocaleString()));
        row.appendChild(el("td", null, result.trigger));
        const cell = el("td");
        cell.appendChild(badge(result.ok ? "ok" : "failed"));
        row.appendChild(cell);
        row.appendChild(el("td", "num", fmtMs(result.duration_ms)));
        row.appendChild(el("td", "mono", (result.stages || []).map((stage) => `${stage.stage}:${stage.ok ? "ok" : stage.error_code || "fail"}`).join(" ")));
        body.appendChild(row);
      }
      table.appendChild(body);
      historyHost.appendChild(table);
    }
  } catch (error) {
    if (seq === patrolLoadSeq) showStatus("err", `patrol failed: ${error.message}`);
  }
}

export function resultRow(label, value) {
  const row = el("div", "row");
  row.appendChild(el("span", "name", label));
  row.appendChild(el("span", "meta mono", value));
  return row;
}
