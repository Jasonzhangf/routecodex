// Providers onboarding wizard and probe terminal.
import { api, badge, el, fmtMs, showStatus } from "../../core.js";
import { confirmDialog, createDirtyGuard, createField, createForm, validators } from "../../form.js";
import { PROBE_STAGES, createProbeTerminal, ensureProbeMetadata, probeStageLabel } from "../../probe.js";
import { describeApiError } from "../provider-models.js";
import { PROVIDER_TYPES, WIZARD_STEPS, actionButton, apiRaw, handlers, inferProviderType, state } from "./context.js";
import { resultRow } from "./patrol.js";

// ---------------------------------------------------------------------------
// onboarding wizard
// ---------------------------------------------------------------------------

function splitList(text) {
  return String(text || "")
    .split(/[\n,]/)
    .map((item) => item.trim())
    .filter(Boolean);
}

function parseHeaderLines(text) {
  const headers = {};
  const invalid = [];
  for (const line of String(text || "").split("\n")) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const index = trimmed.indexOf(":");
    if (index <= 0) {
      invalid.push(trimmed);
      continue;
    }
    headers[trimmed.slice(0, index).trim()] = trimmed.slice(index + 1).trim();
  }
  return { headers, invalid };
}

function candidateFromValues(values) {
  const id = String(values.provider_id || "").trim();
  const defaultModel = String(values.default_model || "").trim();
  const models = splitList(values.models);
  if (defaultModel && !models.includes(defaultModel)) models.unshift(defaultModel);
  const { headers, invalid } = parseHeaderLines(values.headers);
  const modelMap = {};
  for (const model of models) modelMap[model] = { supportsStreaming: true };
  return {
    invalidHeaders: invalid,
    config: {
      version: "2.0.0",
      providerId: id,
      provider: {
        id,
        enabled: true,
        type: values.provider_type,
        baseURL: String(values.base_url || "").trim(),
        defaultModel,
        auth: { apiKey: values.api_key || "" },
        headers,
        models: modelMap,
      },
    },
  };
}

export function buildWizard() {
  const stepsHost = document.getElementById("wizard-steps");
  const bodyHost = document.getElementById("wizard-body");
  const summaryHost = document.getElementById("wizard-summary");
  const actionsHost = document.getElementById("wizard-actions");
  if (!stepsHost || !bodyHost) return null;

  const fields = [
    createField({
      name: "provider_id",
      label: "Provider id",
      required: true,
      hint: "Directory name under provider/ and the route `use` prefix.",
      validate: validators.pattern(/^[A-Za-z0-9._-]+$/, "Use letters, digits, dot, dash or underscore"),
    }),
    createField({
      name: "provider_type",
      label: "Protocol",
      required: true,
      options: PROVIDER_TYPES,
      value: "openai_chat",
      hint: "Confirm the suggestion from the endpoint; the backend compile chain normalizes it.",
    }),
    createField({
      name: "base_url",
      label: "Base URL",
      required: true,
      placeholder: "https://api.example.com/v1",
      validate: validators.url(),
    }),
    createField({
      name: "api_key",
      label: "API key",
      required: true,
      type: "password",
      autocomplete: "off",
      hint: "Stored in the provider config file. It never appears in probe evidence.",
    }),
    createField({
      name: "default_model",
      label: "Default model",
      required: true,
      placeholder: "gpt-5.1",
    }),
    createField({
      name: "models",
      label: "Models",
      type: "textarea",
      rows: 3,
      mono: true,
      hint: "One canonical model id per line (or comma separated). The default model is always included.",
    }),
    createField({
      name: "headers",
      label: "Extra provider headers",
      type: "textarea",
      rows: 2,
      mono: true,
      hint: "Optional `name: value` per line. Values are redacted in probe evidence.",
    }),
  ];
  const form = createForm({ fields });
  summaryHost.innerHTML = "";
  summaryHost.appendChild(form.summary.element);

  const stepHost = el("div");
  const probeTerminal = createProbeTerminal({
    onComplete: (payload) => {
      showStatus(payload.ok ? "ok" : "err", `probe ${payload.ok ? "passed" : "failed"} in ${fmtMs(payload.duration_ms)}`);
    },
  });
  const resultHost = el("div", "panel");

  const dirty = createDirtyGuard({
    snapshot: () => JSON.stringify(form.values()),
    message: "The onboarding wizard has unsaved values. Discard them?",
  });

  function renderSteps() {
    stepsHost.innerHTML = "";
    WIZARD_STEPS.forEach((step, index) => {
      const chip = el("span", `wizard-step${index === state.wizardStep ? " active" : ""}${index < state.wizardStep ? " done" : ""}`, step.label);
      stepsHost.appendChild(chip);
    });
  }

  function renderActions() {
    actionsHost.innerHTML = "";
    if (state.wizardStep > 0) {
      actionsHost.appendChild(actionButton("Back", () => go(state.wizardStep - 1)));
    }
    if (state.wizardStep < WIZARD_STEPS.length - 1) {
      actionsHost.appendChild(actionButton("Next", () => go(state.wizardStep + 1)));
    }
    actionsHost.appendChild(actionButton("Close", async () => {
      if (await dirty.confirmDiscard()) closeWizard();
    }));
  }

  function renderStep() {
    renderSteps();
    renderActions();
    const step = WIZARD_STEPS[state.wizardStep].id;
    bodyHost.innerHTML = "";
    bodyHost.appendChild(stepHost);
    stepHost.innerHTML = "";
    if (step === "credentials") {
      const grid = el("div", "wizard-fields");
      for (const field of fields) grid.appendChild(field.element);
      stepHost.appendChild(grid);
      const infer = el("button", "btn", "Suggest protocol from endpoint");
      infer.type = "button";
      infer.addEventListener("click", () => {
        const suggested = inferProviderType(form.values().base_url, form.values().default_model);
        fields.find((field) => field.name === "provider_type").setValue(suggested);
        showStatus("ok", `suggested protocol: ${suggested} (confirm before validating)`);
      });
      stepHost.appendChild(infer);
      stepHost.appendChild(el("div", "hint", "Values are only written to disk in step 5 (Commit). Steps 2-4 never write."));
      return;
    }
    if (step === "discover") {
      stepHost.appendChild(el("p", "hint", "Model discovery sends one authenticated GET to the provider ({base_url}/models, anthropic /v1/models, gemini /v1beta/models). A failure is reported as-is; no list is guessed."));
      const run = el("button", "btn primary", "Discover models");
      run.addEventListener("click", async () => {
        run.disabled = true;
        resultHost.innerHTML = "";
        try {
          const candidate = wizardCandidate();
          if (!candidate) return;
          const result = await api("/api/providers/discover", { method: "POST", body: JSON.stringify({ config: candidate }) });
          resultHost.appendChild(el("div", "hint", `${result.count} model(s) from ${result.provider_type} at ${result.base_url} (auth alias ${result.auth_alias})`));
          for (const model of result.models) {
            const row = el("div", "row");
            row.appendChild(el("span", "name mono", model));
            const use = actionButton("Use", () => {
              const field = fields.find((item) => item.name === "models");
              const existing = splitList(field.value());
              if (!existing.includes(model)) existing.push(model);
              field.setValue(existing.join("\n"));
              showStatus("ok", `added ${model} to the model list`);
            });
            row.appendChild(use);
            resultHost.appendChild(row);
          }
          const useAll = actionButton("Use all discovered models", () => {
            fields.find((item) => item.name === "models").setValue(result.models.join("\n"));
            showStatus("ok", `model list set from discovery (${result.models.length})`);
          });
          resultHost.appendChild(useAll);
        } catch (error) {
          resultHost.appendChild(el("div", "loading", `discovery failed: ${error.message}`));
          showStatus("err", `discovery failed: ${error.message}`);
        } finally {
          run.disabled = false;
        }
      });
      stepHost.appendChild(run);
      stepHost.appendChild(resultHost);
      return;
    }
    if (step === "validate") {
      stepHost.appendChild(el("p", "hint", "Validation runs the real compile chain in a temporary directory. Nothing is written to the config directory."));
      const run = el("button", "btn primary", "Validate candidate");
      run.addEventListener("click", async () => {
        run.disabled = true;
        resultHost.innerHTML = "";
        try {
          const candidate = wizardCandidate();
          if (!candidate) return;
          const result = await api("/api/providers/validate", { method: "POST", body: JSON.stringify({ config: candidate }) });
          resultHost.appendChild(resultRow("ok", String(result.ok)));
          resultHost.appendChild(resultRow("normalized_type", result.normalized_type || "—"));
          resultHost.appendChild(resultRow("base_url", result.base_url));
          resultHost.appendChild(resultRow("default_model", result.default_model));
          resultHost.appendChild(resultRow("models", (result.models || []).join(", ") || "—"));
          for (const error of result.errors || []) {
            resultHost.appendChild(resultRow(`${error.field} (${error.source})`, error.message));
          }
          if (result.compile_error) resultHost.appendChild(resultRow("compile_error", result.compile_error));
          showStatus(result.ok ? "ok" : "err", result.ok ? "candidate valid" : "candidate rejected — see field errors");
        } catch (error) {
          resultHost.appendChild(el("div", "loading", `validation failed: ${error.message}`));
          showStatus("err", `validation failed: ${error.message}`);
        } finally {
          run.disabled = false;
        }
      });
      stepHost.appendChild(run);
      stepHost.appendChild(resultHost);
      return;
    }
    if (step === "probe") {
      stepHost.appendChild(el("p", "hint", "The probe streams the L1/L2/L3 ladder through the runtime's own builder. Every secret is redacted in the evidence."));
      const stageRow = el("div", "actions");
      stepHost.appendChild(stageRow);
      const run = el("button", "btn primary", "Run probe ladder");
      run.disabled = true;
      const renderStageControls = (stages) => {
        stageRow.textContent = "";
        for (const stage of stages) {
          const label = el("label", "hint");
          const box = el("input");
          box.type = "checkbox";
          box.checked = true;
          box.value = stage;
          label.appendChild(box);
          label.appendChild(document.createTextNode(` ${probeStageLabel(stage)}`));
          stageRow.appendChild(label);
        }
        run.disabled = stages.length === 0;
      };
      if (PROBE_STAGES.length) {
        renderStageControls(PROBE_STAGES);
      } else {
        stageRow.appendChild(el("div", "loading", "loading probe stages…"));
        ensureProbeMetadata().then((stages) => {
          if (!stageRow.isConnected) return;
          renderStageControls(stages);
          if (!stages.length) stageRow.appendChild(el("div", "loading", "probe metadata unavailable"));
        });
      }
      run.addEventListener("click", async () => {
        const stages = [...stageRow.querySelectorAll("input:checked")].map((box) => box.value);
        const candidate = wizardCandidate();
        if (!candidate) return;
        await probeTerminal.run({ config: candidate, stages });
      });
      stepHost.appendChild(run);
      stepHost.appendChild(probeTerminal.element);
      return;
    }
    if (step === "commit") {
      const candidate = wizardCandidate({ silent: true });
      stepHost.appendChild(el("p", "hint", "Commit validates again, then writes provider/<id>/config.v2.toml atomically with a backup and a revision entry."));
      const preview = el("pre", "terminal");
      preview.textContent = JSON.stringify(redactCandidate(candidate), null, 2);
      stepHost.appendChild(preview);
      const reason = createField({ name: "reason", label: "Revision reason", value: "webui provider create" });
      stepHost.appendChild(reason.element);
      const run = el("button", "btn primary", "Commit provider");
      run.addEventListener("click", async () => {
        run.disabled = true;
        resultHost.innerHTML = "";
        try {
          const payload = candidateFromValues(form.values());
          if (payload.invalidHeaders.length) {
            showStatus("err", `invalid header line(s): ${payload.invalidHeaders.join(", ")}`);
            return;
          }
          const exists = state.providers.some((provider) => provider.id === payload.config.provider.id);
          if (exists) {
            const confirmed = await confirmDialog({
              title: `Overwrite provider ${payload.config.provider.id}`,
              message: "This provider already exists. Committing replaces its config file (a backup is written first).",
              confirmLabel: "Overwrite",
              danger: true,
            });
            if (!confirmed) return;
          }
          const path = exists
            ? `/api/providers/${encodeURIComponent(payload.config.provider.id)}`
            : "/api/providers";
          const result = await apiRaw(path, {
            method: exists ? "PUT" : "POST",
            body: JSON.stringify({ config: payload.config, reason: reason.value() }),
          });
          if (!result.ok) {
            resultHost.appendChild(el("div", "loading", `commit failed (${result.status}): ${result.body?.error || JSON.stringify(result.body)}`));
            for (const error of result.body?.errors || []) {
              resultHost.appendChild(resultRow(`${error.field} (${error.source})`, error.message));
            }
            if (result.body?.compile_error) resultHost.appendChild(resultRow("compile_error", result.body.compile_error));
            showStatus("err", `commit failed: ${result.body?.error || result.status}`);
            return;
          }
          resultHost.appendChild(resultRow("provider_id", result.body.provider_id));
          resultHost.appendChild(resultRow("created", String(result.body.created)));
          resultHost.appendChild(resultRow("normalized_type", result.body.normalized_type || "—"));
          resultHost.appendChild(resultRow("path", result.body.path));
          resultHost.appendChild(resultRow("backup", result.body.backup || "none (new file)"));
          resultHost.appendChild(resultRow("source_sha256", result.body.source_sha256));
          resultHost.appendChild(resultRow("revision_seq", String(result.body.revision_seq)));
          showStatus("ok", `${result.body.provider_id} ${result.body.created ? "created" : "updated"} · revision ${result.body.revision_seq}`);
          dirty.markClean();
          await handlers.load?.();
        } finally {
          run.disabled = false;
        }
      });
      stepHost.appendChild(run);
      stepHost.appendChild(resultHost);
      return;
    }
    // route wiring
    stepHost.appendChild(el("p", "hint", "Optional: append this provider/model to a routing pool tier. This writes user routing with a backup and a route.bind revision."));
    const serverSelect = el("select");
    const servers = state.routes?.servers || [];
    for (const server of servers) {
      const option = el("option", null, `${server.server_id}:${server.port}`);
      option.value = server.server_id;
      serverSelect.appendChild(option);
    }
    const poolField = createField({ name: "pool", label: "Pool", value: "default" });
    const tierField = createField({ name: "tier", label: "Tier index", type: "number", value: "0" });
    const modelField = createField({ name: "route_model", label: "Model", hint: "Defaults to the provider default model." });
    stepHost.appendChild(serverSelect);
    stepHost.appendChild(poolField.element);
    stepHost.appendChild(tierField.element);
    stepHost.appendChild(modelField.element);
    if (!servers.length) {
      stepHost.appendChild(el("div", "loading", "no servers found in user routing — bind is unavailable until a server exists"));
    }
    const run = el("button", "btn primary", "Bind route");
    run.addEventListener("click", async () => {
      run.disabled = true;
      resultHost.innerHTML = "";
      try {
        const providerId = String(form.values().provider_id || "").trim();
        const result = await apiRaw("/api/providers/routes/bind", {
          method: "POST",
          body: JSON.stringify({
            provider_id: providerId,
            server_id: serverSelect.value,
            pool: poolField.value(),
            model: modelField.value() || null,
            tier: Number(tierField.value() || 0),
            reason: "webui provider onboarding",
          }),
        });
        if (!result.ok) {
          resultHost.appendChild(el("div", "loading", `bind failed (${result.status}): ${result.body?.error || JSON.stringify(result.body)}`));
          showStatus("err", `bind failed: ${result.body?.error || result.status}`);
          return;
        }
        resultHost.appendChild(resultRow("use_ref", result.body.use_ref));
        resultHost.appendChild(resultRow("already_bound", String(result.body.already_bound)));
        resultHost.appendChild(resultRow("written", String(result.body.written)));
        showStatus("ok", result.body.already_bound ? `${result.body.use_ref} already bound` : `bound ${result.body.use_ref}`);
        await handlers.load?.();
      } finally {
        run.disabled = false;
      }
    });
    stepHost.appendChild(run);
    stepHost.appendChild(resultHost);
  }

  function wizardCandidate(options = {}) {
    const payload = candidateFromValues(form.values());
    if (payload.invalidHeaders.length) {
      if (!options.silent) showStatus("err", `invalid header line(s): ${payload.invalidHeaders.join(", ")}`);
      return null;
    }
    const failures = fields.filter((field) => field.validate());
    if (failures.length) {
      form.summary.show(failures.map((field) => ({ field, message: field.errorElement.textContent })));
      if (!options.silent) showStatus("err", `${failures.length} field(s) need attention`);
      return null;
    }
    return payload.config;
  }

  function redactCandidate(config) {
    if (!config) return config;
    const clone = JSON.parse(JSON.stringify(config));
    if (clone.provider?.auth?.apiKey) clone.provider.auth.apiKey = "***redacted***";
    if (clone.provider?.headers) {
      for (const key of Object.keys(clone.provider.headers)) clone.provider.headers[key] = "***redacted***";
    }
    return clone;
  }

  function go(step) {
    if (step > state.wizardStep && state.wizardStep === 0) {
      if (!form.validateAll()) {
        showStatus("err", "fix the highlighted credential fields first");
        return;
      }
    }
    state.wizardStep = Math.max(0, Math.min(WIZARD_STEPS.length - 1, step));
    renderStep();
  }

  return {
    open() {
      state.wizardStep = 0;
      form.reset({ provider_type: "openai_chat", headers: "", models: "" });
      dirty.markClean();
      document.getElementById("wizard-panel").hidden = false;
      renderStep();
      loadRoutes();
    },
    close: () => closeWizard(),
    dirty,
    go,
    form,
  };
}

let wizard = null;

function closeWizard() {
  const panel = document.getElementById("wizard-panel");
  if (panel) panel.hidden = true;
}

export async function loadRoutes() {
  try {
    state.routes = await api("/api/routes");
  } catch (error) {
    showStatus("err", `routes unavailable: ${error.message}`);
  }
}

export async function openProbeFor(id) {
  const panel = document.getElementById("probe-panel");
  if (!panel) return;
  panel.hidden = false;
  const host = document.getElementById("probe-host");
  const terminal = createProbeTerminal();
  host.innerHTML = "";
  host.appendChild(terminal.element);
  const provider = state.providers.find((item) => item.id === id);
  const interfaceText = provider && provider.interfaces && provider.interfaces.length
    ? ` · ${provider.interfaces.map((item) => item.id).join(", ")}`
    : "";
  document.getElementById("probe-target").textContent = `provider ${id}${interfaceText}`;
  await ensureProbeMetadata();
  terminal.run({ id, model: null, stages: PROBE_STAGES });
}
