// RCC V3 Admin WebUI — Providers view entry.
// feature_id: v3.admin_provider_onboarding (v3/admin-webui/app/views/providers/index.js)
import { showStatus, startAutoRefresh } from "../../core.js";
import { wireDrawer } from "../../drawer.js";
import { initShell } from "../../shell.js";
import { loadProbeMetadata } from "../../probe.js";
import { handlers } from "./context.js";
import { load } from "./inventory.js";
import { buildWizard, loadRoutes, openProbeFor } from "./wizard.js";
import { loadPatrol, renderPatrolProviderOptions, selectPatrolProvider } from "./patrol.js";
import { runImport } from "./bulk-import.js";

wireDrawer();
initShell("providers", {
  title: "Providers",
  subtitle: "Provider inventory, onboarding, probes and patrol",
});

handlers.load = load;
handlers.openProbeFor = openProbeFor;
handlers.renderPatrolProviderOptions = renderPatrolProviderOptions;
handlers.loadPatrol = loadPatrol;
handlers.selectPatrolProvider = selectPatrolProvider;

// Metadata is advisory: inventory, refresh and Patrol navigation must initialize
// independently of this network request. Only the wizard consumes its stage list.
async function initializeWizard() {
  await loadProbeMetadata();
  const wizard = buildWizard();
  document.getElementById("add-provider-btn")?.addEventListener("click", () => wizard?.open());
}
initializeWizard().catch((error) => showStatus("err", `Provider metadata unavailable: ${error.message}`));

document.getElementById("refresh-btn")?.addEventListener("click", load);
document.getElementById("patrol-provider")?.addEventListener("change", (event) => {
  selectPatrolProvider(event.target.value);
});
document.getElementById("import-preview-btn")?.addEventListener("click", () => runImport(true));
document.getElementById("import-run-btn")?.addEventListener("click", () => runImport(false));

loadRoutes();
load();
startAutoRefresh(load);
