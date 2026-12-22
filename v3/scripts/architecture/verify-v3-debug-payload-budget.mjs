#!/usr/bin/env node

// V3 debug/sample fidelity verifier: debug payloads and codex samples must be
// preserved verbatim. All truncation and placeholder machinery is forbidden:
// payload budgets, omitted-item placeholders, oversized-string truncation,
// key truncation, stream-capture truncation, and media placeholders.

import fs from "node:fs";
import path, { dirname, resolve } from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const configuredRoot = String(process.env.ROUTECODEX_V3_SOURCE_ROOT ?? "").trim();
const root = configuredRoot
  ? resolve(configuredRoot)
  : resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const failures = [];

function readRequired(relative) {
  const file = path.join(root, relative);
  if (!fs.existsSync(file)) {
    failures.push(`missing required source: ${relative}`);
    return "";
  }
  return fs.readFileSync(file, "utf8");
}

function requireMatch(source, pattern, label) {
  if (!pattern.test(source)) failures.push(label);
}

function forbidMatch(source, pattern, label) {
  if (pattern.test(source)) failures.push(label);
}

function countMatches(source, pattern) {
  const flags = pattern.flags.includes("g") ? pattern.flags : `${pattern.flags}g`;
  return (source.match(new RegExp(pattern.source, flags)) ?? []).length;
}

const debug = readRequired("v3/crates/routecodex-v3-debug/src/lib.rs");
const debugTests = readRequired(
  "v3/crates/routecodex-v3-debug/tests/debug_runtime_contract.rs",
);
const server = readRequired("v3/crates/routecodex-v3-server/src/lib.rs");
const serverLiveSnapshot = readRequired(
  "v3/crates/routecodex-v3-server/src/live_snapshot.rs",
);
const serverFramesHttpJson = readRequired(
  "v3/crates/routecodex-v3-server/src/frames/http_json.rs",
);
const serverFramesSse = readRequired(
  "v3/crates/routecodex-v3-server/src/frames/sse_frames.rs",
);
const v3FunctionMap = readRequired("docs/architecture/v3-function-map.yml");
const functionMap = readRequired("docs/architecture/function-map.yml");
const v3ResourceMap = readRequired(
  "docs/architecture/v3-resource-operation-map.yml",
);
const resourceMap = readRequired("docs/architecture/resource-operation-map.yml");
const v3VerificationMap = readRequired(
  "docs/architecture/v3-verification-map.yml",
);
const verificationMap = readRequired("docs/architecture/verification-map.yml");
const workflow = readRequired(".github/workflows/test.yml");
let packageJson = {};
try {
  packageJson = JSON.parse(readRequired("package.json"));
} catch (error) {
  failures.push(`package.json is not valid JSON: ${error.message}`);
}

// 占位符与截断机制必须物理不存在。
const placeholderPattern =
  /ROUTECODEX_DEBUG_|__routecodex_debug_|V3_DEBUG_MAX_|V3DebugPayloadBudget|payload_budget_exhausted_placeholder|serialized_payload_budget_exceeded_placeholder|object_items_omitted_placeholder|array_items_omitted_placeholder|normalize_debug_object_key|should_omit_debug_media_string/;
forbidMatch(
  debug,
  placeholderPattern,
  "Debug crate must not contain any truncation or placeholder machinery",
);
forbidMatch(
  server,
  /ROUTECODEX_DEBUG_|__routecodex_debug_/,
  "Server must not contain debug truncation or placeholder markers",
);
forbidMatch(
  debugTests,
  /assert!\([^!\n]*\.contains\("ROUTECODEX_DEBUG_|assert!\([^!\n]*contains\("ROUTECODEX_DEBUG_/,
  "Debug contract tests must not assert placeholder presence",
);

// 样本落盘唯一化：server 禁止保留任何零散持久化实现，只能调 debug crate 的
// V3CodexSampleStore；截断/占位对采样无意义，样本必须保真。
const sampleStore = readRequired(
  "v3/crates/routecodex-v3-debug/src/sample_store.rs",
);
requireMatch(
  sampleStore,
  /pub struct V3CodexSampleStore/,
  "Codex-sample persistence must be owned by a single V3CodexSampleStore",
);
requireMatch(
  sampleStore,
  /pub const V3_CODEX_SAMPLE_REQUEST_RETENTION: usize = 100;/,
  "Codex-sample retention must default to 100 requests",
);
// 样本捕获策略唯一化：全文件恰好一处 should_persist 定义，语义由
// 决策表 @table:decisions object=CodexSamplePersistAdmission 裁决；所有写入
// 路径都必须先经该策略裁定（force 错误证据在 disabled 下仍必须落盘）。
const shouldPersistDefs = countMatches(sampleStore, /\bfn should_persist\(/);
if (shouldPersistDefs !== 1) {
  failures.push(
    `V3CodexSampleStore must own exactly one capture policy, found ${shouldPersistDefs} should_persist definitions`,
  );
}
requireMatch(
  sampleStore,
  /fn should_persist\(&self, force: bool, status: Option<u16>\) -> bool \{\s*decide_sample_persist_admission\(\s*self\.enabled,\s*self\.error_samples_only,\s*force,\s*status,\s*routecodex_v3_config::internal::v3_error_sample_skip_statuses\(\),\s*\)\s*\}/,
  "The single capture policy must be decided by decide_sample_persist_admission over the store's own switches",
);
// 每条写入路径都必须经 should_persist 裁定，且门禁必须先于任何落盘动作。
requireMatch(
  sampleStore,
  /pub fn persist\([\s\S]{0,400}?self\.persist_with_clock\(/,
  "persist must delegate to the single gated write path",
);
requireMatch(
  sampleStore,
  /pub fn enqueue_persist[\s\S]{0,200}?if !self\.should_persist\(job\.force, job\.status\) \{\s*return Ok\(\(\)\);\s*\}/,
  "The queued write path must gate on the capture policy",
);
const capturePolicyCallSites = countMatches(
  sampleStore,
  /if !self\.should_persist\(/,
);
if (capturePolicyCallSites !== 2) {
  failures.push(
    `Every sample write path must be gated by the capture policy: expected 2 gated call sites, found ${capturePolicyCallSites}`,
  );
}
const persistWithClockAt = sampleStore.indexOf("fn persist_with_clock<F>(");
const persistGateAt = sampleStore.indexOf(
  "if !self.should_persist(force, status)",
  persistWithClockAt,
);
const sampleFileCreateAt = sampleStore.indexOf("fs::File::create(&path)");
if (
  persistWithClockAt < 0 ||
  persistGateAt < persistWithClockAt ||
  sampleFileCreateAt < 0 ||
  persistGateAt > sampleFileCreateAt
) {
  failures.push(
    "The sample write path must consult the capture policy before creating any sample file",
  );
}
if (countMatches(sampleStore, /fs::File::create\(&path\)/) !== 1) {
  failures.push("Sample payload files must be created by exactly one gated write path");
}
// force 语义：决策表必须显式声明「force 且未被 skip → 放行」与
// 「force 且被 skip → 拒绝」，两行的 enabled/error_samples_only 均为 None，
// 即 force 绕过 disabled 且与采样开关无关；放行口只允许一个。
const admissionTableAt = sampleStore.indexOf("const SAMPLE_PERSIST_ADMISSION_RULES");
const admissionTableEnd = sampleStore.indexOf("];", admissionTableAt);
const admissionTable =
  admissionTableAt >= 0 && admissionTableEnd > admissionTableAt
    ? sampleStore.slice(admissionTableAt, admissionTableEnd)
    : "";
requireMatch(
  admissionTable,
  /\(true, None, None, Some\(true\), false\),\s*\(true, None, None, Some\(false\), true\),/,
  "V3CodexSampleStore must own one capture policy and force-write error evidence even when disabled",
);
const admissionRows = [
  ...admissionTable.matchAll(
    /\(\s*(true|false)\s*,\s*(None|Some\((?:true|false)\))\s*,\s*(None|Some\((?:true|false)\))\s*,\s*(None|Some\((?:true|false)\))\s*,\s*(true|false)\s*\)/g,
  ),
];
const forcedAdmitRows = admissionRows.filter(
  (row) => row[1] === "true" && row[5] === "true",
);
const forcedRows = admissionRows.filter((row) => row[1] === "true");
if (forcedAdmitRows.length !== 1 || forcedRows.length !== 2) {
  failures.push(
    `Force-write admission must be exactly one admit row and one skip-status deny row, found ${forcedRows.length} forced rows and ${forcedAdmitRows.length} admit rows`,
  );
}

requireMatch(
  sampleStore,
  /pub fn enqueue_persist[\s\S]*if !self\.should_persist\(job\.force, job\.status\) \{\s*return Ok\(\(\)\);\s*\}[\s\S]*let failure_request_id/,
  "Skipped samples must not occupy queue slots or byte budget",
);
requireMatch(
  sampleStore,
  /pub fn enforce_listener_retention\(&self, (?:_)?port: u16\)/,
  "V3CodexSampleStore must own startup listener retention",
);
requireMatch(
  sampleStore,
  /fn resolve_v3_codex_samples_root\(\)\s*->\s*Result<PathBuf,\s*String>[\s\S]*requires HOME[\s\S]*requires non-empty HOME/,
  "Codex-sample filesystem root resolution must reject missing or blank HOME",
);
for (const leaked of [
  /fn resolve_v3_codex_samples_root/,
  /fn format_v3_codex_sample_endpoint_dir/,
  /fn encode_v3_codex_sample_path_segment/,
  /fn persist_v3_codex_sample_payload_unchecked/,
  /fn enforce_v3_codex_sample_request_retention/,
  /fn enforce_v3_codex_sample_listener_retention/,
  /codex_sample_persistence: Arc<Mutex/,
  /V3_CODEX_SAMPLE_REQUEST_RETENTION: usize = 100/,
]) {
  forbidMatch(
    server,
    leaked,
    "Server must not reimplement codex-sample persistence (unique owner is V3CodexSampleStore)",
  );
  forbidMatch(
    serverLiveSnapshot,
    leaked,
    "Server live-snapshot module must not reimplement codex-sample persistence (unique owner is V3CodexSampleStore)",
  );
}
requireMatch(
  server,
  /codex_sample_store: Arc<routecodex_v3_debug::V3CodexSampleStore>/,
  "Server listener state must hold the single V3CodexSampleStore",
);
requireMatch(
  serverLiveSnapshot,
  /persist_v3_error_evidence_payload[\s\S]*?state\s*\.codex_sample_store\s*\.enqueue_persist\([\s\S]*?V3CodexSamplePersistJob[\s\S]*?force:\s*true,/,
  "Error evidence must enqueue force-write samples even when sampling is disabled",
);
requireMatch(
  sampleStore,
  /async fn run_v3_codex_sample_persist_worker[\s\S]*persist_v3_codex_sample_persist_job[\s\S]*V3CodexSamplePersistQueueMessage::Barrier/,
  "The single Debug worker must drain queued sample writes and provide a completion barrier",
);
requireMatch(
  sampleStore,
  /fn record_v3_codex_sample_persist_failure[\s\S]*failures\.record[\s\S]*codex sample persist failed/,
  "Asynchronous sample write failures must be retained in a bounded ledger and logged",
);
requireMatch(
  sampleStore,
  /unbounded_channel\(\)[\s\S]*V3_CODEX_SAMPLE_PERSIST_JOB_OVERHEAD_BYTES[\s\S]*try_acquire_many_owned[\s\S]*sender\.send\(message\)/,
  "Sample persistence must bound pending samples by payload bytes plus a fixed per-job overhead instead of a fixed message count",
);
requireMatch(
  sampleStore,
  /queued_payload_bytes:[\s\S]*Semaphore[\s\S]*serialized_v3_codex_sample_payload_size[\s\S]*try_acquire_many_owned/,
  "Queued and in-flight sample payload bytes must stay within the declared byte budget",
);
requireMatch(
  sampleStore,
  /fn persist_failure_snapshot[\s\S]*\.snapshot\(\)/,
  "A barrier must observe failures without clearing the shutdown failure ledger",
);
requireMatch(
  sampleStore,
  /pub async fn shutdown[\s\S]*self\.store\.persist_failures\(\)/,
  "Worker shutdown must report the residual failure ledger",
);
requireMatch(
  sampleStore,
  /pub fn persist_failures[\s\S]*ledger\.take\(\)/,
  "Terminal failure reporting must drain the ledger only at shutdown",
);
requireMatch(
  sampleStore,
  /V3_CODEX_SAMPLE_PERSIST_FAILURE_LIMIT[\s\S]*additional_failures[\s\S]*additional codex sample persistence failures omitted/,
  "Failure ledger overflow must remain bounded and report its omitted count",
);
forbidMatch(
  sampleStore,
  /V3_CODEX_SAMPLE_PERSIST_QUEUE_CAPACITY|try_send\(message\)/,
  "Sample persistence must not drop a queued sample when a fixed message-count bound is exceeded",
);
forbidMatch(
  sampleStore,
  /persist_failures\.lock\(\)\.ok\(\)/,
  "Sample persistence failures must never be dropped when the failure ledger lock is poisoned",
);
requireMatch(
  serverLiveSnapshot,
  /fn v3_codex_sample_scope_allows[\s\S]*state\.codex_sample_store\.is_enabled\(\)/,
  "Direct-sample scope gate must consult the store enablement flag",
);
requireMatch(
  serverFramesHttpJson,
  /fn build_v3_debug_runtime_from_manifest[\s\S]*unwrap_or\(200\) as usize[\s\S]*unwrap_or\(200\) as usize/,
  "In-memory raw request/response retention must default to 200",
);
const configTypes = readRequired("v3/crates/routecodex-v3-config/src/types.rs");
const configValidate = readRequired(
  "v3/crates/routecodex-v3-config/src/validate.rs",
);
requireMatch(
  configTypes,
  /pub codex_samples: Option<bool>/,
  "Authoring config must allow explicit codex_samples override",
);
requireMatch(
  configValidate,
  /codex_samples:\s*authoring\.codex_samples\.unwrap_or\(false\),/,
  "Config compilation must preserve explicit codex samples authorization and default to false",
);

// 保真语义必须存在：全量捕获 + 原样诊断投影。
requireMatch(
  debug,
  /pub fn project_debug_value_verbatim\(_policy:\s*&V3RedactionPolicy,\s*value:\s*Value\)\s*->\s*Value\s*\{\s*value\s*\}/,
  "debug payload projection must preserve the complete value verbatim",
);
requireMatch(
  debug,
  /pub struct V3DebugBoundedTextCapture[\s\S]*pub fn append[\s\S]*self\.bytes\.extend_from_slice\(bytes\)/,
  "BoundedTextCapture must append full stream text without truncation",
);
if (/Value::String\("\[REDACTED\]"\.to_string\(\)/.test(debug)) {
  throw new Error("Debug payload projection must not generate [REDACTED]");
}

requireMatch(
  serverLiveSnapshot,
  /raw_sse:\s*Arc<Mutex<V3DebugBoundedTextCapture>>/,
  "Server SSE recorders must use Debug-owned capture",
);
const directProjectionStart = serverFramesSse.indexOf(
  "fn responses_direct_output_response_with_console(",
);
let directProjectionEnd = serverFramesSse.indexOf(
  "\npub(crate) fn wrap_v3_direct_committed_sse_console_stream(",
  directProjectionStart,
);
if (directProjectionEnd === -1) {
  directProjectionEnd = serverFramesSse.indexOf(
    "pub(crate) fn wrap_v3_direct_committed_sse_console_stream(",
    directProjectionStart,
  );
}
const directProjection =
  directProjectionStart >= 0 && directProjectionEnd > directProjectionStart
    ? serverFramesSse.slice(directProjectionStart, directProjectionEnd)
    : "";
requireMatch(
  directProjection,
  /V3Server16Body::Sse\(stream\)[\s\S]*v3_client_sse_body\(stream,\s*keepalive\)/,
  "Direct SSE projection must inject server keepalive (client/provider decoupled)",
);
forbidMatch(
  directProjection,
  /v3_client_sse_body\(stream,\s*None\)/,
  "Direct SSE projection must not pass keepalive=None for success streams",
);
for (const testName of [
  "debug_side_channel_preserves_large_history_arrays_verbatim",
  "debug_stream_capture_preserves_full_text_verbatim",
  "debug_side_channel_preserves_media_and_oversized_strings_verbatim",
]) {
  requireMatch(debugTests, new RegExp(`fn ${testName}\\b`), `${testName} must exist`);
}
for (const [source, label] of [
  [v3FunctionMap, "V3 function map"],
  [functionMap, "global function map"],
  [v3VerificationMap, "V3 verification map"],
  [verificationMap, "global verification map"],
]) {
  requireMatch(
    source,
    /feature_id:\s*v3\.codex_sample_retention_snap_scope\b/,
    `${label} must register v3.codex_sample_retention_snap_scope`,
  );
  requireMatch(
    source,
    /verify:v3-debug-payload-budget/,
    `${label} must bind the V3 debug sample-fidelity gate`,
  );
}
for (const [source, label] of [
  [v3ResourceMap, "V3 resource map"],
  [resourceMap, "global resource map"],
]) {
  requireMatch(
    source,
    /resource_id:\s*v3\.debug\.payload_budget\b/,
    `${label} must register v3.debug.payload_budget`,
  );
}

const scripts = packageJson.scripts ?? {};
for (const scriptName of [
  "verify:v3-debug-payload-budget",
  "test:v3-debug-payload-budget-red-fixtures",
]) {
  if (typeof scripts[scriptName] !== "string") {
    failures.push(`package.json is missing ${scriptName}`);
  }
}
if (
  typeof scripts["build:v3-cli"] !== "string" ||
  !scripts["build:v3-cli"].includes("verify:v3-debug-payload-budget")
) {
  failures.push("build:v3-cli must run verify:v3-debug-payload-budget");
}
requireMatch(workflow, /npm --prefix v3 run verify:ci/, "CI must dispatch the canonical V3 verification stack");

if (failures.length > 0) {
  console.error("[verify:v3-debug-payload-budget] FAIL");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("[verify:v3-debug-payload-budget] PASS");
