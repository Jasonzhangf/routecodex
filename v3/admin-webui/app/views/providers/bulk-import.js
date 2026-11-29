// Providers bulk import with dry-run preview and partial-success retry.
import { api, badge, el, showStatus } from "../../core.js";
import { handlers, state } from "./context.js";

// ---------------------------------------------------------------------------
// bulk import
// ---------------------------------------------------------------------------

export async function runImport(dryRun) {
  const textarea = document.getElementById("import-text");
  const resultsHost = document.getElementById("import-results");
  const summaryHost = document.getElementById("import-summary");
  const text = textarea.value;
  if (!text.trim()) {
    showStatus("err", "paste at least one provider document first");
    return;
  }
  state.importText = text;
  try {
    const result = await api("/api/providers/import", {
      method: "POST",
      body: JSON.stringify({ text, dry_run: dryRun, reason: dryRun ? "webui import preview" : "webui bulk import" }),
    });
    summaryHost.textContent = `${dryRun ? "preview" : "import"}: ${result.written} written, ${result.failed} failed, ${result.retry?.count || 0} retryable`;
    resultsHost.innerHTML = "";
    const table = el("table");
    const head = el("thead");
    const headRow = el("tr");
    for (const label of ["#", "Provider", "Result", "Retryable", "Detail"]) headRow.appendChild(el("th", null, label));
    head.appendChild(headRow);
    table.appendChild(head);
    const body = el("tbody");
    for (const item of result.items) {
      const row = el("tr");
      row.appendChild(el("td", "num", String(item.index)));
      row.appendChild(el("td", null, item.provider_id || "—"));
      const cell = el("td");
      cell.appendChild(badge(item.ok ? "ok" : "failed"));
      row.appendChild(cell);
      row.appendChild(el("td", null, item.retryable ? "yes" : "no"));
      const detail = [
        item.parse_error,
        item.compile_error,
        ...(item.errors || []).map((error) => `${error.field}: ${error.message}`),
        item.written ? `written · revision ${item.revision_seq}` : null,
      ].filter(Boolean).join(" · ");
      row.appendChild(el("td", "mono", detail || "—"));
      body.appendChild(row);
    }
    table.appendChild(body);
    resultsHost.appendChild(table);
    if (result.retry?.count) {
      const retryBtn = el("button", "btn", `Load ${result.retry.count} retryable document(s) into the editor`);
      retryBtn.addEventListener("click", () => {
        textarea.value = result.retry.text;
        showStatus("ok", "retryable documents loaded — press Import to retry them");
      });
      resultsHost.appendChild(retryBtn);
    }
    showStatus(result.failed ? "warn" : "ok", `import ${dryRun ? "preview" : "complete"}: ${result.written} written, ${result.failed} failed`);
    if (!dryRun && result.written) handlers.load?.();
  } catch (error) {
    showStatus("err", `import failed: ${error.message}`);
  }
}
