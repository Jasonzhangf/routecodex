// RCC V3 Admin WebUI — Providers view entry.
// feature_id: v3.admin_provider_onboarding (v3/admin-webui/app/views/providers/index.js)
import { startAutoRefresh } from "../../core.js";
import { wireDrawer } from "../../drawer.js";
import { initShell } from "../../shell.js";
import { handlers } from "./context.js";
import { load } from "./inventory.js";
import { buildWizard, loadRoutes, openProbeFor } from "./wizard.js";
import { loadPatrol, renderPatrolProviderOptions, selectPatrolProvider } from "./patrol.js";
import { runImport } from "./bulk-import.js";
import { ensureProbeMetadata } from "../../probe.js";

wireDrawer();
initShell("providers", {
  title: "Providers",
  subtitle: "Provider inventory, onboarding, probes and patrol",
});
ensureProbeMetadata().catch(() => {});

handlers.load = load;
handlers.openProbeFor = openProbeFor;
handlers.renderPatrolProviderOptions = renderPatrolProviderOptions;
handlers.loadPatrol = loadPatrol;
handlers.selectPatrolProvider = selectPatrolProvider;

const wizard = buildWizard();
document.getElementById("add-provider-btn")?.addEventListener("click", () => wizard?.open());
document.getElementById("refresh-btn")?.addEventListener("click", load);
document.getElementById("patrol-provider")?.addEventListener("change", (event) => {
  selectPatrolProvider(event.target.value);
});
document.getElementById("import-preview-btn")?.addEventListener("click", () => runImport(true));
document.getElementById("import-run-btn")?.addEventListener("click", () => runImport(false));

loadRoutes();
load();
startAutoRefresh(load);
