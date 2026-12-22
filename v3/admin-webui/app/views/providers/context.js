// Shared state and helpers for Providers view submodules.
import { el } from "../../core.js";
import { requireAdminSession } from "../../shell.js";

export const WIZARD_STEPS = [
  { id: "credentials", label: "1 Credentials" },
  { id: "discover", label: "2 Discover models" },
  { id: "validate", label: "3 Validate" },
  { id: "probe", label: "4 Probe" },
  { id: "commit", label: "5 Commit" },
  { id: "route", label: "6 Wire route (optional)" },
];

export const PROVIDER_TYPES = [
  { value: "openai_chat", label: "openai_chat (OpenAI-compatible chat)" },
  { value: "responses", label: "responses (OpenAI Responses API)" },
  { value: "anthropic", label: "anthropic (Messages API)" },
  { value: "gemini", label: "gemini (generateContent)" },
];

// @table:decisions object=ProviderTypeInference module=providers
const PROVIDER_TYPE_INFERENCE = Object.freeze([
  { state: "provider_type", op: "anthropic", needles: ["anthropic", "claude"] },
  { state: "provider_type", op: "gemini", needles: ["generativelanguage", "gemini"] },
  { state: "provider_type", op: "responses", needles: ["/responses"] },
]);

const DEFAULT_PROVIDER_TYPE = "openai_chat";

/** Suggest a provider protocol from the endpoint/model text. The first matching
 *  needle wins; the backend compile chain remains the authority. */
export function inferProviderType(baseUrl, model) {
  const text = `${baseUrl} ${model}`.toLowerCase();
  const hit = PROVIDER_TYPE_INFERENCE.find((row) =>
    row.needles.some((needle) => text.includes(needle)),
  );
  return hit ? hit.op : DEFAULT_PROVIDER_TYPE;
}

export const state = {
  providers: [],
  overview: null,
  routes: null,
  wizardStep: 0,
  patrolProvider: null,
  patrolDirty: false,
  patrolEditorProvider: null,
  patrolEditorEpoch: 0,
  importText: "",
  selectedProviders: new Set(),
};

export const handlers = {
  load: null,
  openProbeFor: null,
  renderPatrolProviderOptions: null,
  loadPatrol: null,
  selectPatrolProvider: null,
};

/** Raw request helper for endpoints whose error bodies carry structured detail. */
export async function apiRaw(path, options = {}) {
  const token = await requireAdminSession();
  const response = await fetch(path, {
    ...options,
    headers: {
      "Content-Type": "application/json",
      "x-routecodex-admin-token": token,
      ...(options.headers || {}),
    },
  });
  const text = await response.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = text;
  }
  return { ok: response.ok, status: response.status, body };
}

export function actionButton(label, handler) {
  const button = el("button", "btn", label);
  button.addEventListener("click", (event) => {
    event.stopPropagation();
    handler();
  });
  return button;
}
