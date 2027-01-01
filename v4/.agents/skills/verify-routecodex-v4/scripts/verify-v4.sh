#!/usr/bin/env bash
set -euo pipefail

ACTION="${1:-all}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
V4_ROOT="$(cd "${SCRIPT_DIR}/../../../.." && pwd)"
SCRATCH_BASE="${V4_ROOT}/build-control/temp"
EVIDENCE_BASE="${V4_ROOT}/.appsdk-control/verification/routecodex-v4/evidence"
RUN_ID_FILE="${SCRATCH_BASE}/.current-run-id"

if [[ -n "${RCCV4_RUN_ID:-}" ]]; then
  RUN_ID="${RCCV4_RUN_ID}"
elif [[ "${ACTION}" != "launch" && "${ACTION}" != "all" && -f "${RUN_ID_FILE}" ]]; then
  RUN_ID="$(cat "${RUN_ID_FILE}")"
else
  RUN_ID="run-$(date -u +%Y%m%dT%H%M%SZ)-$$"
fi

SCRATCH_DIR="${SCRATCH_BASE}/${RUN_ID}"
ISO_HOME="${SCRATCH_DIR}/home"
STATE_DIR="${SCRATCH_DIR}/state"
EVIDENCE_DIR="${EVIDENCE_BASE}/${RUN_ID}"
BIN_PATH="${RCCV4_BIN:-${CARGO_TARGET_DIR:-${V4_ROOT}/target}/debug/rccv4}"
MOCK_PID=""
SERVER_PID=""

stop_pid() {
  local pid="${1:-}"
  if [[ -n "${pid}" ]] && kill -0 "${pid}" 2>/dev/null; then
    kill -TERM "${pid}" 2>/dev/null || true
    for _ in $(seq 1 20); do
      kill -0 "${pid}" 2>/dev/null || return 0
      sleep 0.1
    done
    kill -KILL "${pid}" 2>/dev/null || true
  fi
}

cleanup_procs() {
  local sdir state_file child_pid sup_pid
  for sdir in "${STATE_DIR}" "${SCRATCH_DIR}/m6-state" "${SCRATCH_DIR}/m7-state"; do
    state_file="${sdir}/supervisor-state.json"
    if [[ -f "${state_file}" ]]; then
      sup_pid="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("supervisor_pid",""))' "${state_file}" 2>/dev/null || true)"
      child_pid="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("child_pid",""))' "${state_file}" 2>/dev/null || true)"
      stop_pid "${sup_pid}"
      stop_pid "${child_pid}"
    fi
  done
  stop_pid "${SERVER_PID}"
  stop_pid "${MOCK_PID}"
  [[ -f "${SCRATCH_DIR}/server.pid" ]] && stop_pid "$(cat "${SCRATCH_DIR}/server.pid" 2>/dev/null || true)"
  [[ -f "${SCRATCH_DIR}/mock.pid" ]] && stop_pid "$(cat "${SCRATCH_DIR}/mock.pid" 2>/dev/null || true)"
  SERVER_PID=""
  MOCK_PID=""
}
trap cleanup_procs EXIT

pick_free_port() {
  python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}

do_launch() {
  mkdir -p "${ISO_HOME}" "${STATE_DIR}" "${EVIDENCE_DIR}" "${SCRATCH_BASE}"
  echo "${RUN_ID}" > "${RUN_ID_FILE}"
  if [[ -z "${RCCV4_BIN:-}" ]]; then
    cargo build --manifest-path "${V4_ROOT}/Cargo.toml" -p v4-runtime --bin rccv4
  fi
  test -x "${BIN_PATH}"
  printf 'run_id=%s\nbinary=%s\niso_home=%s\nstate_dir=%s\n' "${RUN_ID}" "${BIN_PATH}" "${ISO_HOME}" "${STATE_DIR}" > "${EVIDENCE_DIR}/binary-identity.txt"
}

do_doctor() {
  test -x "${BIN_PATH}"
  test -d "${ISO_HOME}"
  test -d "${EVIDENCE_DIR}"
  [[ "${ISO_HOME}" != "${HOME}" ]]
  case "${ISO_HOME}" in
    */.rcc*|/tmp/*) echo "DOCTOR_FAIL: unsafe home" >&2; exit 1 ;;
  esac
  printf '{"status":"ok","binary":"%s","iso_home":"%s","state_dir":"%s"}\n' "${BIN_PATH}" "${ISO_HOME}" "${STATE_DIR}" > "${EVIDENCE_DIR}/doctor.json"
}

write_fixtures() {
  cat > "${SCRATCH_DIR}/valid.toml" <<'EOF'
version = 2
[providers.p1]
protocol = "openai-chat"
base_url = "https://example.invalid/v1"
models = ["m1"]
[providers.p1.auth]
type = "api_key"
[[providers.p1.auth.entries]]
alias = "k1"
api_key = "sk-test-static"
[servers.main]
enabled = true
bind = "127.0.0.1"
port = 14444
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]
[servers.main.routes.default]
tiers = [[{ provider = "p1", model = "m1" }]]
EOF
  sed 's/type = "api_key"/type = "oauth"/' "${SCRATCH_DIR}/valid.toml" > "${SCRATCH_DIR}/oauth.toml"
  sed 's/"gemini-chat"/"unknown-proto"/' "${SCRATCH_DIR}/valid.toml" > "${SCRATCH_DIR}/bad-protocol.toml"
  sed '/\[servers.main.routes.default\]/,$d' "${SCRATCH_DIR}/valid.toml" > "${SCRATCH_DIR}/missing-default.toml"
}

write_live_config() {
  local server_port="$1" mock_port="$2" cfg_path="$3" compat_line="${4:-}"
  cat > "${cfg_path}" <<EOF
version = 2
[providers.p1]
protocol = "openai-chat"
base_url = "http://127.0.0.1:${mock_port}/p1/v1"
models = ["m1"]
${compat_line}
[providers.p1.auth]
type = "api_key"
[[providers.p1.auth.entries]]
alias = "k1"
api_key = "sk-mock-p1"
[providers.p2]
protocol = "openai-chat"
base_url = "http://127.0.0.1:${mock_port}/p2/v1"
models = ["m1"]
[providers.p2.auth]
type = "api_key"
[[providers.p2.auth.entries]]
alias = "k2"
api_key = "sk-mock-p2"
[servers.main]
enabled = true
bind = "127.0.0.1"
port = ${server_port}
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]
[servers.main.routes.default]
tiers = [
  [{ provider = "p1", model = "m1" }],
  [{ provider = "p2", model = "m1" }],
]
EOF
}

run_expect() {
  local name="$1" expect_rc="$2"
  shift 2
  local rc=0
  HOME="${ISO_HOME}" "$@" > "${EVIDENCE_DIR}/${name}.stdout" 2> "${EVIDENCE_DIR}/${name}.stderr" || rc=$?
  if [[ "${expect_rc}" == "zero" && "${rc}" -ne 0 ]]; then
    echo "DRIVE_FAIL(${name}): expected 0 got ${rc}" >&2; cat "${EVIDENCE_DIR}/${name}.stderr" >&2; exit 1
  fi
  if [[ "${expect_rc}" == "nonzero" && "${rc}" -eq 0 ]]; then
    echo "DRIVE_FAIL(${name}): expected nonzero got 0" >&2; exit 1
  fi
  printf '%s=%s\n' "${name}" "${rc}" >> "${EVIDENCE_DIR}/exit-codes.txt"
}

wait_for_tcp() {
  local host="$1" port="$2"
  for _ in $(seq 1 50); do
    python3 -c 'import socket,sys; s=socket.create_connection((sys.argv[1], int(sys.argv[2])), 0.2); s.close()' "${host}" "${port}" > /dev/null 2>&1 && return 0
    sleep 0.05
  done
  echo "DRIVE_FAIL: mock upstream did not listen on ${host}:${port}" >&2; exit 1
}

wait_for_health() {
  local url="$1"
  for _ in $(seq 1 50); do
    curl -sf --max-time 1 "${url}" > /dev/null 2>&1 && return 0
    sleep 0.1
  done
  echo "DRIVE_FAIL: server did not become healthy at ${url}" >&2; exit 1
}

post_json() {
  local url="$1" body="$2" out_body="$3" out_meta="$4" extra_hdr="${5:-}" rc=0
  if [[ -n "${extra_hdr}" ]]; then
    curl -sS --max-time 5 -o "${out_body}" -w '%{http_code}' \
      -H 'Content-Type: application/json' -H "${extra_hdr}" -d "${body}" "${url}" \
      > "${out_meta}" 2> "${out_meta}.stderr" || rc=$?
  else
    curl -sS --max-time 5 -o "${out_body}" -w '%{http_code}' \
      -H 'Content-Type: application/json' -d "${body}" "${url}" \
      > "${out_meta}" 2> "${out_meta}.stderr" || rc=$?
  fi
  printf ' rc=%s\n' "${rc}" >> "${out_meta}"
}

start_server() {
  local cfg="$1" port="$2" log_tag="$3"
  rm -rf "${STATE_DIR}"; mkdir -p "${STATE_DIR}"
  HOME="${ISO_HOME}" "${BIN_PATH}" server start -c "${cfg}" --state-dir "${STATE_DIR}" \
    > "${EVIDENCE_DIR}/${log_tag}.stdout" 2> "${EVIDENCE_DIR}/${log_tag}.stderr" &
  SERVER_PID=$!
  echo "${SERVER_PID}" > "${SCRATCH_DIR}/server.pid"
  wait_for_health "http://127.0.0.1:${port}/health"
  for _ in $(seq 1 50); do
    test -f "${STATE_DIR}/supervisor-state.json" && return 0
    sleep 0.05
  done
  echo "DRIVE_FAIL: supervisor-state.json did not appear at ${STATE_DIR}" >&2; exit 1
}

stop_supervised() {
  local tag="$1" sup_pid="${SERVER_PID}"
  run_expect "${tag}" zero "${BIN_PATH}" server stop --state-dir "${STATE_DIR}"
  if [[ -n "${sup_pid}" ]]; then
    for _ in $(seq 1 20); do
      kill -0 "${sup_pid}" 2>/dev/null || { SERVER_PID=""; return 0; }
      sleep 0.05
    done
    echo "DRIVE_FAIL(${tag}): supervisor PID ${sup_pid} still alive after stop" >&2; exit 1
  fi
  SERVER_PID=""
}

verify_evidence() {
  python3 - "${EVIDENCE_DIR}" "$1" "${RUN_ID}" "${V4_ROOT}/skeleton/v4-runtime/Cargo.toml" <<'PY'
import json, pathlib, re, sys
ev = pathlib.Path(sys.argv[1])
reqs = [json.loads(line) for line in pathlib.Path(sys.argv[2]).read_text().splitlines() if line.strip()]
ver_match = re.search(r'^version\s*=\s*"([^"]+)"', pathlib.Path(sys.argv[4]).read_text(), re.M)
assert ver_match, f"version not found in {sys.argv[4]}"
expected_ver = ver_match.group(1)

h1 = json.loads((ev / "health.body").read_text())
assert h1["status"] == "ok" and h1["version"] == expected_ver and h1["generation"] == 1 and h1["supervisor_pid"] > 0, h1
assert h1.get("server_id") == "main" and h1.get("port", 0) > 0, h1
sup_pid = h1["supervisor_pid"]
st1 = json.loads((ev / "status-gen1.stdout").read_text())
assert st1["alive"] is True and st1["generation"] == 1 and st1["supervisor_pid"] == sup_pid, st1
rs2 = json.loads((ev / "restart-gen2.stdout").read_text())
assert rs2["generation"] == 2 and rs2["supervisor_pid"] == sup_pid, rs2
h2 = json.loads((ev / "health-gen2.body").read_text())
assert h2["status"] == "ok" and h2["version"] == expected_ver and h2["generation"] == 2 and h2["supervisor_pid"] == sup_pid, h2
assert (ev / "post-restart-chat.meta").read_text().startswith("200") and "CHAT_JSON_OK" in (ev / "post-restart-chat.body").read_text()
stopped = json.loads((ev / "stop.stdout").read_text())
assert stopped.get("status") == "stopped", stopped

inspect = json.loads((ev / "inspect.body").read_text())
assert inspect["object_count"] == 10 and len(inspect["objects"]) == 10 and "provider_health" in inspect, inspect

assert (ev / "chat-json.meta").read_text().startswith("200") and "CHAT_JSON_OK" in (ev / "chat-json.body").read_text()
sse_chat = (ev / "chat-sse.body").read_text()
assert (ev / "chat-sse.meta").read_text().startswith("200") and "CHAT_SSE_OK" in sse_chat and "data: [DONE]" in sse_chat

assert (ev / "responses-json.meta").read_text().startswith("200")
rj = json.loads((ev / "responses-json.body").read_text())
assert rj.get("object") == "response" and rj.get("status") == "completed" and "RESP_JSON_OK" in json.dumps(rj), rj
rsse = (ev / "responses-sse.body").read_text()
assert (ev / "responses-sse.meta").read_text().startswith("200") and "response.completed" in rsse and "RESP_SSE_OK" in rsse, rsse

assert (ev / "messages-json.meta").read_text().startswith("200")
mj = json.loads((ev / "messages-json.body").read_text())
assert mj.get("type") == "message" and mj.get("role") == "assistant" and "MSG_JSON_OK" in json.dumps(mj), mj
msse = (ev / "messages-sse.body").read_text()
assert (ev / "messages-sse.meta").read_text().startswith("200") and "message_stop" in msse and "MSG_SSE_OK" in msse, msse

assert (ev / "gemini-json.meta").read_text().startswith("200")
gj = json.loads((ev / "gemini-json.body").read_text())
assert gj["candidates"][0]["content"]["parts"] and "GEMINI_JSON_OK" in json.dumps(gj), gj

assert (ev / "tool-harvest.meta").read_text().startswith("200")
th = json.loads((ev / "tool-harvest.body").read_text())
choice = th["choices"][0]
assert choice["finish_reason"] == "tool_calls", th
tcs = choice["message"]["tool_calls"]
assert tcs and tcs[0]["function"]["name"] == "get_weather", th
assert json.loads(tcs[0]["function"]["arguments"]).get("city") == "SF", th
content = choice["message"].get("content") or ""
assert "<tool_call>" not in content and "<invoke" not in content, th

ws_turns = json.loads((ev / "ws-responses.json").read_text())
assert len(ws_turns) == 2, ws_turns
assert ws_turns[0].get("object") == "response" and "WS_TURN1_OK" in json.dumps(ws_turns[0]), ws_turns
assert ws_turns[1].get("object") == "response" and "WS_TURN2_OK" in json.dumps(ws_turns[1]), ws_turns

assert (ev / "compat-deepseek.meta").read_text().startswith("200")
c_reqs = [r for r in reqs if "SCENARIO_COMPAT_DEEPSEEK" in r["prompt"]]
assert c_reqs, "missing compat request in mock log"
c_body = c_reqs[-1]["body"]
assert "store" not in c_body and "max_completion_tokens" not in c_body and c_body.get("max_tokens") == 123, c_body

assert (ev / "relay-messages.meta").read_text().startswith("200")
rm = json.loads((ev / "relay-messages.body").read_text())
assert rm.get("type") == "message" and "RELAY_MSG_OK" in json.dumps(rm), rm
r_reqs = [r for r in reqs if "SCENARIO_RELAY_MSG" in r["prompt"]]
assert r_reqs and r_reqs[-1]["path"].endswith("/chat/completions"), r_reqs

assert (ev / "failover-empty.meta").read_text().startswith("200") and "EMPTY_RECOVERED_BY_P2" in (ev / "failover-empty.body").read_text()
assert [r["provider"] for r in reqs if "SCENARIO_EMPTY" in r["prompt"]] == ["p1", "p2"]
assert (ev / "failover-500.meta").read_text().startswith("200") and "FAILOVER_RECOVERED_BY_P2" in (ev / "failover-500.body").read_text()
assert [r["provider"] for r in reqs if "SCENARIO_500" in r["prompt"]] == ["p1", "p2"]

abort_meta = (ev / "failover-429-abort.meta").read_text().strip()
abort_body = (ev / "failover-429-abort.body").read_text() if (ev / "failover-429-abort.body").exists() else ""
assert not abort_meta.startswith("429") and not abort_meta.startswith("200"), abort_meta
assert "RAW_UPSTREAM_429_SECRET" not in abort_body and "429" not in abort_body, abort_body
assert [r["provider"] for r in reqs if "SCENARIO_429_ALL" in r["prompt"]] == ["p1", "p2"]

summary = {
    "run_id": sys.argv[3], "status": "pass",
    "checks": [
        "config-valid", "config-oauth-rejected", "config-bad-protocol", "config-missing-default",
        "ontology-inspect", "server-health", "server-inspect", "lifecycle-status-gen1",
        "lifecycle-restart-gen2", "lifecycle-post-restart-chat", "lifecycle-stop-clean",
        "chat-json-forwarding", "chat-sse-forwarding", "responses-json", "responses-sse",
        "messages-json", "messages-sse", "gemini-json", "relay-cross-protocol",
        "compat-deepseek-console", "tool-harvest-structured", "responses-ws",
        "failover-empty-200", "failover-500", "failover-429-abort",
        "dialect-provider-dir", "route-classify-image", "session-affinity", "multi-key-rotation",
        "reasoning-empty-502-and-passthrough", "previous-response-continuation",
        "non-vision-image-fallback", "compat-profiles-and-namespace-roundtrip",
        "upstream-sse-folding-matrix", "custom-provider-headers",
        "multi-port-detached-lifecycle", "models-list-endpoint",
        "incremental-sse-and-empty-failover", "protocol-auth-headers",
        "images-generations-forwarding", "turn-route-split-and-access-log",
        "single-port-canary-filter", "responses-compat-sanitize",
        "key-and-model-cooldown-failover",
    ],
    "supervisor_pid": sup_pid, "mock_request_count": len(reqs), "abort_meta": abort_meta,
}
(ev / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
PY
}

drive_http_suite() {
  local mock_port server_port live_cfg compat_cfg mock_log base
  mock_port="$(pick_free_port)"
  server_port="$(pick_free_port)"
  while [[ "${server_port}" == "${mock_port}" || "${server_port}" == "4444" || "${server_port}" == "7777" ]]; do
    server_port="$(pick_free_port)"
  done
  live_cfg="${SCRATCH_DIR}/live.toml"
  compat_cfg="${SCRATCH_DIR}/compat.toml"
  mock_log="${EVIDENCE_DIR}/mock-requests.jsonl"
  : > "${mock_log}"
  write_live_config "${server_port}" "${mock_port}" "${live_cfg}"
  write_live_config "${server_port}" "${mock_port}" "${compat_cfg}" 'compat_profile = "deepseek_console"'

  python3 "${SCRIPT_DIR}/mock_upstream.py" "${mock_port}" "${mock_log}" \
    > "${EVIDENCE_DIR}/mock.stdout" 2> "${EVIDENCE_DIR}/mock.stderr" &
  MOCK_PID=$!
  echo "${MOCK_PID}" > "${SCRATCH_DIR}/mock.pid"
  wait_for_tcp "127.0.0.1" "${mock_port}"

  start_server "${live_cfg}" "${server_port}" "server"
  base="http://127.0.0.1:${server_port}"
  curl -sf --max-time 3 "${base}/health" > "${EVIDENCE_DIR}/health.body"
  curl -sf --max-time 3 "${base}/_routecodex/inspect" > "${EVIDENCE_DIR}/inspect.body"
  run_expect "status-gen1" zero "${BIN_PATH}" server status --state-dir "${STATE_DIR}"

  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_JSON"}]}' "${EVIDENCE_DIR}/chat-json.body" "${EVIDENCE_DIR}/chat-json.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","stream":true,"messages":[{"role":"user","content":"SCENARIO_SSE"}]}' "${EVIDENCE_DIR}/chat-sse.body" "${EVIDENCE_DIR}/chat-sse.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_TOOL_HARVEST"}]}' "${EVIDENCE_DIR}/tool-harvest.body" "${EVIDENCE_DIR}/tool-harvest.meta"
  post_json "${base}/v1/responses" '{"model":"m1","input":"SCENARIO_RESP_JSON"}' "${EVIDENCE_DIR}/responses-json.body" "${EVIDENCE_DIR}/responses-json.meta"
  post_json "${base}/v1/responses" '{"model":"m1","stream":true,"input":"SCENARIO_RESP_SSE"}' "${EVIDENCE_DIR}/responses-sse.body" "${EVIDENCE_DIR}/responses-sse.meta"
  post_json "${base}/v1/messages" '{"model":"m1","max_tokens":64,"messages":[{"role":"user","content":"SCENARIO_MSG_JSON"}]}' "${EVIDENCE_DIR}/messages-json.body" "${EVIDENCE_DIR}/messages-json.meta"
  post_json "${base}/v1/messages" '{"model":"m1","stream":true,"max_tokens":64,"messages":[{"role":"user","content":"SCENARIO_MSG_SSE"}]}' "${EVIDENCE_DIR}/messages-sse.body" "${EVIDENCE_DIR}/messages-sse.meta"
  post_json "${base}/v1beta/models/m1:generateContent" '{"contents":[{"role":"user","parts":[{"text":"SCENARIO_GEMINI_JSON"}]}]}' "${EVIDENCE_DIR}/gemini-json.body" "${EVIDENCE_DIR}/gemini-json.meta"

  python3 "${SCRIPT_DIR}/ws_probe.py" "127.0.0.1" "${server_port}" "/v1/responses" \
    '{"model":"m1","input":"SCENARIO_WS_TURN1"}' '{"model":"m1","input":"SCENARIO_WS_TURN2"}' \
    > "${EVIDENCE_DIR}/ws-responses.json"

  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_EMPTY"}]}' "${EVIDENCE_DIR}/failover-empty.body" "${EVIDENCE_DIR}/failover-empty.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_500"}]}' "${EVIDENCE_DIR}/failover-500.body" "${EVIDENCE_DIR}/failover-500.meta"

  run_expect "restart-gen2" zero "${BIN_PATH}" server restart --state-dir "${STATE_DIR}"
  curl -sf --max-time 3 "${base}/health" > "${EVIDENCE_DIR}/health-gen2.body"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_JSON"}]}' "${EVIDENCE_DIR}/post-restart-chat.body" "${EVIDENCE_DIR}/post-restart-chat.meta"
  stop_supervised "stop"

  start_server "${compat_cfg}" "${server_port}" "server-compat"
  post_json "${base}/v1/chat/completions" '{"model":"m1","store":true,"max_completion_tokens":123,"messages":[{"role":"user","content":"SCENARIO_COMPAT_DEEPSEEK"}]}' "${EVIDENCE_DIR}/compat-deepseek.body" "${EVIDENCE_DIR}/compat-deepseek.meta"
  post_json "${base}/v1/messages" '{"model":"m1","max_tokens":64,"messages":[{"role":"user","content":"SCENARIO_RELAY_MSG"}]}' "${EVIDENCE_DIR}/relay-messages.body" "${EVIDENCE_DIR}/relay-messages.meta"
  stop_supervised "stop-compat"

  start_server "${live_cfg}" "${server_port}" "server-429"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_429_ALL"}]}' "${EVIDENCE_DIR}/failover-429-abort.body" "${EVIDENCE_DIR}/failover-429-abort.meta"
  stop_supervised "stop-429"

  local dialect_dir="${SCRATCH_DIR}/dialect"
  python3 "${SCRIPT_DIR}/verify_m4.py" write "${dialect_dir}" "${server_port}" "${mock_port}"
  run_expect "dialect-config-check" zero "${BIN_PATH}" config check -c "${dialect_dir}/config.toml"
  start_server "${dialect_dir}/config.toml" "${server_port}" "server-dialect"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_DIALECT_TEXT"}]}' "${EVIDENCE_DIR}/dialect-text.body" "${EVIDENCE_DIR}/dialect-text.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":[{"type":"text","text":"SCENARIO_IMAGE"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}}]}]}' "${EVIDENCE_DIR}/dialect-image.body" "${EVIDENCE_DIR}/dialect-image.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_ROTATE_1"}]}' "${EVIDENCE_DIR}/dialect-rotate-1.body" "${EVIDENCE_DIR}/dialect-rotate-1.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_ROTATE_2"}]}' "${EVIDENCE_DIR}/dialect-rotate-2.body" "${EVIDENCE_DIR}/dialect-rotate-2.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_AFFINITY_1"}]}' "${EVIDENCE_DIR}/dialect-affinity-1.body" "${EVIDENCE_DIR}/dialect-affinity-1.meta" 'x-session-id: sess-42'
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_AFFINITY_2"}]}' "${EVIDENCE_DIR}/dialect-affinity-2.body" "${EVIDENCE_DIR}/dialect-affinity-2.meta" 'x-session-id: sess-42'
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_AFFINITY_500"}]}' "${EVIDENCE_DIR}/dialect-affinity-500.body" "${EVIDENCE_DIR}/dialect-affinity-500.meta" 'x-session-id: sess-42'
  stop_supervised "stop-dialect"

  local m5_dir="${SCRATCH_DIR}/m5"
  python3 "${SCRIPT_DIR}/verify_m5.py" write "${m5_dir}" "${server_port}" "${mock_port}"
  start_server "${m5_dir}/m5-main.toml" "${server_port}" "server-m5-main"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_REASONING_ONLY"}]}' "${EVIDENCE_DIR}/m5-reasoning-only.body" "${EVIDENCE_DIR}/m5-reasoning-only.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_REASONING_PLUS_TEXT"}]}' "${EVIDENCE_DIR}/m5-reasoning-text.body" "${EVIDENCE_DIR}/m5-reasoning-text.meta"
  post_json "${base}/v1/responses" '{"model":"m1","input":"SCENARIO_CONT_TURN1"}' "${EVIDENCE_DIR}/m5-cont-1.body" "${EVIDENCE_DIR}/m5-cont-1.meta"
  post_json "${base}/v1/responses" '{"model":"m1","previous_response_id":"resp-cont-1","input":"SCENARIO_CONT_TURN2"}' "${EVIDENCE_DIR}/m5-cont-2.body" "${EVIDENCE_DIR}/m5-cont-2.meta"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_M5_HEADER"}]}' "${EVIDENCE_DIR}/m5-header.body" "${EVIDENCE_DIR}/m5-header.meta"
  stop_supervised "stop-m5-main"

  start_server "${m5_dir}/m5-novision.toml" "${server_port}" "server-m5-novision"
  post_json "${base}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":[{"type":"text","text":"SCENARIO_NONVISION_IMG"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}}]}]}' "${EVIDENCE_DIR}/m5-nonvision.body" "${EVIDENCE_DIR}/m5-nonvision.meta"
  stop_supervised "stop-m5-novision"

  start_server "${m5_dir}/m5-compat.toml" "${server_port}" "server-m5-compat"
  post_json "${base}/v1/chat/completions" '{"model":"m1","parallel_tool_calls":true,"max_completion_tokens":77,"messages":[{"role":"user","content":"SCENARIO_COMPAT_TOOL"}]}' "${EVIDENCE_DIR}/m5-compat-tool.body" "${EVIDENCE_DIR}/m5-compat-tool.meta"
  stop_supervised "stop-m5-compat"

  for sse_pair in "resp:RESP" "ant:ANT" "gem:GEM"; do
    local sse_tag="${sse_pair%%:*}" sse_upper="${sse_pair##*:}"
    start_server "${m5_dir}/m5-sse-${sse_tag}.toml" "${server_port}" "server-m5-sse-${sse_tag}"
    post_json "${base}/v1/chat/completions" "{\"model\":\"m1\",\"messages\":[{\"role\":\"user\",\"content\":\"SCENARIO_SSE_FOLD_${sse_upper}\"}]}" "${EVIDENCE_DIR}/m5-sse-${sse_tag}.body" "${EVIDENCE_DIR}/m5-sse-${sse_tag}.meta"
    stop_supervised "stop-m5-sse-${sse_tag}"
  done

  local m6_dir="${SCRATCH_DIR}/m6" port_a port_b port_c base_a base_b base_c m6_state m7_state
  port_a="${server_port}"
  port_b="$(pick_free_port)"
  while [[ "${port_b}" == "${mock_port}" || "${port_b}" == "${port_a}" || "${port_b}" == "4444" || "${port_b}" == "7777" || "${port_b}" == "10000" ]]; do
    port_b="$(pick_free_port)"
  done
  port_c="$(pick_free_port)"
  while [[ "${port_c}" == "${mock_port}" || "${port_c}" == "${port_a}" || "${port_c}" == "${port_b}" || "${port_c}" == "4444" || "${port_c}" == "7777" || "${port_c}" == "10000" ]]; do
    port_c="$(pick_free_port)"
  done
  base_a="http://127.0.0.1:${port_a}"
  base_b="http://127.0.0.1:${port_b}"
  base_c="http://127.0.0.1:${port_c}"
  m6_state="${SCRATCH_DIR}/m6-state"
  m7_state="${SCRATCH_DIR}/m7-state"
  python3 "${SCRIPT_DIR}/verify_m6.py" write "${m6_dir}" "${port_a}" "${port_b}" "${port_c}" "${mock_port}"

  rm -rf "${m6_state}"; mkdir -p "${m6_state}"
  run_expect "m6-start" zero "${BIN_PATH}" start -c "${m6_dir}/m6-multi.toml" --state-dir "${m6_state}"
  curl -sf --max-time 3 "${base_a}/health" > "${EVIDENCE_DIR}/m6-health-a-g1.body"
  curl -sf --max-time 3 "${base_b}/health" > "${EVIDENCE_DIR}/m6-health-b-g1.body"
  run_expect "m6-status" zero "${BIN_PATH}" status --state-dir "${m6_state}"
  curl -sf --max-time 3 "${base_a}/v1/models" > "${EVIDENCE_DIR}/m6-models-a.body"
  curl -sf --max-time 3 "${base_b}/v1/models" > "${EVIDENCE_DIR}/m6-models-b.body"
  post_json "${base_a}/v1/images/generations" '{"prompt":"a calm lake"}' "${EVIDENCE_DIR}/m6-images.body" "${EVIDENCE_DIR}/m6-images.meta"
  post_json "${base_b}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_SPLIT_MAIN"}]}' "${EVIDENCE_DIR}/m6-split.body" "${EVIDENCE_DIR}/m6-split.meta"
  post_json "${base_a}/v1/chat/completions" '{"model":"m1","stream":true,"messages":[{"role":"user","content":"SCENARIO_STREAM_CHAT"}]}' "${EVIDENCE_DIR}/m6-stream-chat.body" "${EVIDENCE_DIR}/m6-stream-chat.meta"
  post_json "${base_a}/v1/chat/completions" '{"model":"m1","stream":true,"messages":[{"role":"user","content":"SCENARIO_STREAM_EMPTY_SSE"}]}' "${EVIDENCE_DIR}/m6-stream-empty.body" "${EVIDENCE_DIR}/m6-stream-empty.meta"
  run_expect "m6-watch" zero "${BIN_PATH}" watch -n 20 --no-wait --state-dir "${m6_state}"
  run_expect "m6-watch-nocolor" zero "${BIN_PATH}" watch -n 20 --no-wait --no-color --state-dir "${m6_state}"
  run_expect "m6-watch-json" zero "${BIN_PATH}" watch -n 20 --no-wait --json --state-dir "${m6_state}"
  run_expect "m6-restart" zero "${BIN_PATH}" restart --state-dir "${m6_state}"
  curl -sf --max-time 3 "${base_a}/health" > "${EVIDENCE_DIR}/m6-health-a-g2.body"
  curl -sf --max-time 3 "${base_b}/health" > "${EVIDENCE_DIR}/m6-health-b-g2.body"
  run_expect "m6-stop" zero "${BIN_PATH}" stop --state-dir "${m6_state}"

  for m6_pair in \
    'resp|/v1/responses|{"model":"m-resp","stream":true,"input":"SCENARIO_STREAM_RESP"}|m6-stream-resp' \
    'ant|/v1/messages|{"model":"m-ant","max_tokens":32,"messages":[{"role":"user","content":"SCENARIO_ANTHROPIC_AUTH"}]}|m6-ant-auth' \
    'gem|/v1beta/models/m-gem:generateContent|{"contents":[{"role":"user","parts":[{"text":"SCENARIO_GEMINI_AUTH"}]}]}|m6-gem-auth'; do
    local m6_tag="${m6_pair%%|*}" m6_rest="${m6_pair#*|}"
    local m6_path="${m6_rest%%|*}" m6_rest2="${m6_rest#*|}"
    local m6_payload="${m6_rest2%%|*}" m6_out="${m6_rest2#*|}"
    start_server "${m6_dir}/m6-${m6_tag}.toml" "${port_a}" "server-m6-${m6_tag}"
    post_json "${base_a}${m6_path}" "${m6_payload}" "${EVIDENCE_DIR}/${m6_out}.body" "${EVIDENCE_DIR}/${m6_out}.meta"
    stop_supervised "stop-m6-${m6_tag}"
  done

  rm -rf "${m7_state}"; mkdir -p "${m7_state}"
  run_expect "m7-canary-start" zero "${BIN_PATH}" start -c "${m6_dir}/m6-multi.toml" --port "${port_c}" --state-dir "${m7_state}"
  curl -sf --max-time 3 "${base_c}/health" > "${EVIDENCE_DIR}/m7-canary-health-g1.body"
  run_expect "m7-canary-status" zero "${BIN_PATH}" status --state-dir "${m7_state}"
  run_expect "m7-canary-restart" zero "${BIN_PATH}" restart --state-dir "${m7_state}"
  curl -sf --max-time 3 "${base_c}/health" > "${EVIDENCE_DIR}/m7-canary-health-g2.body"
  run_expect "m7-canary-stop" zero "${BIN_PATH}" stop --state-dir "${m7_state}"

  start_server "${m6_dir}/m7-strip.toml" "${port_a}" "server-m7-strip"
  post_json "${base_a}/v1/responses" '{"model":"m-strip","input":[{"type":"reasoning","id":"r1","encrypted_content":"FOREIGN_CIPHER_XYZ","summary":[]},{"type":"agent_message","content":[{"type":"encrypted_content","data":"BAD"},{"type":"output_text","text":"SCENARIO_M7_STRIP"}]}],"tools":[{"type":"function","function":{"name":"nested_fn","description":"desc","parameters":{"type":"object"}}}]}' "${EVIDENCE_DIR}/m7-strip.body" "${EVIDENCE_DIR}/m7-strip.meta"
  stop_supervised "stop-m7-strip"

  start_server "${m6_dir}/m7-keys.toml" "${port_a}" "server-m7-keys"
  post_json "${base_a}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_M7_KEY401"}]}' "${EVIDENCE_DIR}/m7-key401-1.body" "${EVIDENCE_DIR}/m7-key401-1.meta"
  post_json "${base_a}/v1/chat/completions" '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_M7_KEY401"}]}' "${EVIDENCE_DIR}/m7-key401-2.body" "${EVIDENCE_DIR}/m7-key401-2.meta"
  stop_supervised "stop-m7-keys"

  cleanup_procs
  python3 "${SCRIPT_DIR}/verify_m4.py" verify "${EVIDENCE_DIR}" "${mock_log}"
  python3 "${SCRIPT_DIR}/verify_m5.py" verify "${EVIDENCE_DIR}" "${mock_log}"
  python3 "${SCRIPT_DIR}/verify_m6.py" verify "${EVIDENCE_DIR}" "${mock_log}" "${port_a}" "${port_b}" "${port_c}"
  verify_evidence "${mock_log}"
}

do_drive() {
  : > "${EVIDENCE_DIR}/exit-codes.txt"
  write_fixtures
  run_expect "config-valid" zero "${BIN_PATH}" config check -c "${SCRATCH_DIR}/valid.toml"
  run_expect "config-oauth-rejected" nonzero "${BIN_PATH}" config check -c "${SCRATCH_DIR}/oauth.toml"
  run_expect "config-bad-protocol" nonzero "${BIN_PATH}" config check -c "${SCRATCH_DIR}/bad-protocol.toml"
  run_expect "config-missing-default" nonzero "${BIN_PATH}" config check -c "${SCRATCH_DIR}/missing-default.toml"
  run_expect "ontology-inspect" zero "${BIN_PATH}" ontology inspect

  grep -q '"status": "ok"' "${EVIDENCE_DIR}/config-valid.stdout" || grep -q '"status":"ok"' "${EVIDENCE_DIR}/config-valid.stdout"
  grep -qi 'oauth' "${EVIDENCE_DIR}/config-oauth-rejected.stderr"
  python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["object_count"]==10 and len(d["objects"])==10' "${EVIDENCE_DIR}/ontology-inspect.stdout"
  drive_http_suite
}

do_cleanup() {
  cleanup_procs
  rm -rf "${SCRATCH_DIR}" "${RUN_ID_FILE}"
  test -f "${EVIDENCE_DIR}/summary.json"
  echo "EVIDENCE_SURVIVED=${EVIDENCE_DIR}/summary.json"
}

case "${ACTION}" in
  launch) do_launch ;;
  doctor) do_doctor ;;
  drive) do_drive ;;
  cleanup) do_cleanup ;;
  all) do_launch; do_doctor; do_drive; do_cleanup ;;
  *) echo "usage: $0 {launch|doctor|drive|cleanup|all}" >&2; exit 2 ;;
esac
