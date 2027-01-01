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
  mkdir -p "${ISO_HOME}" "${EVIDENCE_DIR}" "${SCRATCH_BASE}"
  echo "${RUN_ID}" > "${RUN_ID_FILE}"
  if [[ -z "${RCCV4_BIN:-}" ]]; then
    cargo build --manifest-path "${V4_ROOT}/Cargo.toml" -p v4-runtime --bin rccv4
  fi
  test -x "${BIN_PATH}"
  printf 'run_id=%s\nbinary=%s\niso_home=%s\n' "${RUN_ID}" "${BIN_PATH}" "${ISO_HOME}" > "${EVIDENCE_DIR}/binary-identity.txt"
}

do_doctor() {
  test -x "${BIN_PATH}"
  test -d "${ISO_HOME}"
  test -d "${EVIDENCE_DIR}"
  [[ "${ISO_HOME}" != "${HOME}" ]]
  case "${ISO_HOME}" in
    */.rcc*|/tmp/*) echo "DOCTOR_FAIL: unsafe home" >&2; exit 1 ;;
  esac
  printf '{"status":"ok","binary":"%s","iso_home":"%s"}\n' "${BIN_PATH}" "${ISO_HOME}" > "${EVIDENCE_DIR}/doctor.json"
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
  local server_port="$1" mock_port="$2" cfg_path="$3"
  cat > "${cfg_path}" <<EOF
version = 2
[providers.p1]
protocol = "openai-chat"
base_url = "http://127.0.0.1:${mock_port}/p1/v1"
models = ["m1"]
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
endpoints = ["openai-chat"]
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
    echo "DRIVE_FAIL(${name}): expected 0 got ${rc}" >&2
    cat "${EVIDENCE_DIR}/${name}.stderr" >&2
    exit 1
  fi
  if [[ "${expect_rc}" == "nonzero" && "${rc}" -eq 0 ]]; then
    echo "DRIVE_FAIL(${name}): expected nonzero got 0" >&2
    exit 1
  fi
  printf '%s=%s\n' "${name}" "${rc}" >> "${EVIDENCE_DIR}/exit-codes.txt"
}

wait_for_tcp() {
  local host="$1" port="$2"
  for _ in $(seq 1 50); do
    python3 -c 'import socket,sys; s=socket.create_connection((sys.argv[1], int(sys.argv[2])), 0.2); s.close()' "${host}" "${port}" > /dev/null 2>&1 && return 0
    sleep 0.05
  done
  echo "DRIVE_FAIL: mock upstream did not listen on ${host}:${port}" >&2
  exit 1
}

wait_for_health() {
  local url="$1"
  for _ in $(seq 1 50); do
    curl -sf --max-time 1 "${url}" > /dev/null 2>&1 && return 0
    sleep 0.1
  done
  echo "DRIVE_FAIL: server did not become healthy at ${url}" >&2
  exit 1
}

post_chat() {
  local url="$1" body="$2" out_body="$3" out_meta="$4"
  local rc=0
  curl -sS --max-time 5 -o "${out_body}" -w '%{http_code}' \
    -H 'Content-Type: application/json' -d "${body}" "${url}" \
    > "${out_meta}" 2> "${out_meta}.stderr" || rc=$?
  printf ' rc=%s\n' "${rc}" >> "${out_meta}"
}

start_server() {
  local cfg="$1" port="$2" log_tag="$3"
  HOME="${ISO_HOME}" ROUTECODEX_V4_STATE_DIR="${SCRATCH_DIR}" \
    "${BIN_PATH}" server start -c "${cfg}" \
    > "${EVIDENCE_DIR}/${log_tag}.stdout" 2> "${EVIDENCE_DIR}/${log_tag}.stderr" &
  SERVER_PID=$!
  echo "${SERVER_PID}" > "${SCRATCH_DIR}/server.pid"
  wait_for_health "http://127.0.0.1:${port}/health"
}

drive_http_suite() {
  local mock_port server_port live_cfg mock_log base
  mock_port="$(pick_free_port)"
  server_port="$(pick_free_port)"
  while [[ "${server_port}" == "${mock_port}" || "${server_port}" == "4444" || "${server_port}" == "7777" ]]; do
    server_port="$(pick_free_port)"
  done
  live_cfg="${SCRATCH_DIR}/live.toml"
  mock_log="${EVIDENCE_DIR}/mock-requests.jsonl"
  : > "${mock_log}"
  write_live_config "${server_port}" "${mock_port}" "${live_cfg}"

  python3 "${SCRIPT_DIR}/mock_upstream.py" "${mock_port}" "${mock_log}" \
    > "${EVIDENCE_DIR}/mock.stdout" 2> "${EVIDENCE_DIR}/mock.stderr" &
  MOCK_PID=$!
  echo "${MOCK_PID}" > "${SCRATCH_DIR}/mock.pid"
  wait_for_tcp "127.0.0.1" "${mock_port}"

  start_server "${live_cfg}" "${server_port}" "server"
  base="http://127.0.0.1:${server_port}"

  curl -sf --max-time 3 "${base}/health" > "${EVIDENCE_DIR}/health.body"
  curl -sf --max-time 3 "${base}/_routecodex/inspect" > "${EVIDENCE_DIR}/inspect.body"

  post_chat "${base}/v1/chat/completions" \
    '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_JSON"}]}' \
    "${EVIDENCE_DIR}/chat-json.body" "${EVIDENCE_DIR}/chat-json.meta"
  post_chat "${base}/v1/chat/completions" \
    '{"model":"m1","stream":true,"messages":[{"role":"user","content":"SCENARIO_SSE"}]}' \
    "${EVIDENCE_DIR}/chat-sse.body" "${EVIDENCE_DIR}/chat-sse.meta"
  post_chat "${base}/v1/chat/completions" \
    '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_EMPTY"}]}' \
    "${EVIDENCE_DIR}/failover-empty.body" "${EVIDENCE_DIR}/failover-empty.meta"
  post_chat "${base}/v1/chat/completions" \
    '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_500"}]}' \
    "${EVIDENCE_DIR}/failover-500.body" "${EVIDENCE_DIR}/failover-500.meta"

  stop_pid "${SERVER_PID}"
  SERVER_PID=""
  start_server "${live_cfg}" "${server_port}" "server-429"
  post_chat "${base}/v1/chat/completions" \
    '{"model":"m1","messages":[{"role":"user","content":"SCENARIO_429_ALL"}]}' \
    "${EVIDENCE_DIR}/failover-429-abort.body" "${EVIDENCE_DIR}/failover-429-abort.meta"

  cleanup_procs

  python3 - "${EVIDENCE_DIR}" "${mock_log}" "${RUN_ID}" <<'PY'
import json, pathlib, sys
ev = pathlib.Path(sys.argv[1])
reqs = [json.loads(line) for line in pathlib.Path(sys.argv[2]).read_text().splitlines() if line.strip()]

health = json.loads((ev / "health.body").read_text())
assert health["status"] == "ok" and health["version"] == "v4-m1" and health["generation"] == 1, health

inspect = json.loads((ev / "inspect.body").read_text())
assert inspect["object_count"] == 10 and len(inspect["objects"]) == 10, inspect
assert "provider_health" in inspect, inspect

assert (ev / "chat-json.meta").read_text().startswith("200"), (ev / "chat-json.meta").read_text()
assert "CHAT_JSON_OK" in (ev / "chat-json.body").read_text()

assert (ev / "chat-sse.meta").read_text().startswith("200"), (ev / "chat-sse.meta").read_text()
sse_text = (ev / "chat-sse.body").read_text()
assert "CHAT_SSE_OK" in sse_text and "data: [DONE]" in sse_text, sse_text

assert (ev / "failover-empty.meta").read_text().startswith("200")
assert "EMPTY_RECOVERED_BY_P2" in (ev / "failover-empty.body").read_text()
sempty = [r["provider"] for r in reqs if "SCENARIO_EMPTY" in r["prompt"]]
assert sempty == ["p1", "p2"], f"SCENARIO_EMPTY order mismatch: {sempty}"

assert (ev / "failover-500.meta").read_text().startswith("200")
assert "FAILOVER_RECOVERED_BY_P2" in (ev / "failover-500.body").read_text()
s500 = [r["provider"] for r in reqs if "SCENARIO_500" in r["prompt"]]
assert s500 == ["p1", "p2"], f"SCENARIO_500 order mismatch: {s500}"

abort_meta = (ev / "failover-429-abort.meta").read_text().strip()
abort_path = ev / "failover-429-abort.body"
abort_body = abort_path.read_text() if abort_path.exists() else ""
assert not abort_meta.startswith("429"), f"leaked HTTP 429: {abort_meta}"
assert not abort_meta.startswith("200"), f"fake 200 on 429 abort: {abort_meta}"
assert "RAW_UPSTREAM_429_SECRET" not in abort_body, f"leaked 429 body: {abort_body}"
assert "429" not in abort_body, f"leaked 429 text: {abort_body}"
s429 = [r["provider"] for r in reqs if "SCENARIO_429_ALL" in r["prompt"]]
assert s429 == ["p1", "p2"], f"SCENARIO_429_ALL order mismatch: {s429}"

summary = {
    "run_id": sys.argv[3],
    "status": "pass",
    "checks": [
        "config-valid", "config-oauth-rejected", "config-bad-protocol", "config-missing-default",
        "ontology-inspect", "server-health", "server-inspect", "chat-json-forwarding",
        "chat-sse-forwarding", "failover-empty-200", "failover-500", "failover-429-abort",
    ],
    "mock_request_count": len(reqs),
    "abort_meta": abort_meta,
}
(ev / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
PY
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
  python3 -c '
import json, sys
data = json.load(open(sys.argv[1]))
assert data["object_count"] == 10 and len(data["objects"]) == 10
' "${EVIDENCE_DIR}/ontology-inspect.stdout"

  drive_http_suite
}

do_cleanup() {
  cleanup_procs
  rm -rf "${SCRATCH_DIR}"
  rm -f "${RUN_ID_FILE}"
  test -f "${EVIDENCE_DIR}/summary.json"
  echo "EVIDENCE_SURVIVED=${EVIDENCE_DIR}/summary.json"
}

case "${ACTION}" in
  launch) do_launch ;;
  doctor) do_doctor ;;
  drive) do_drive ;;
  cleanup) do_cleanup ;;
  all)
    do_launch
    do_doctor
    do_drive
    do_cleanup
    ;;
  *)
    echo "usage: $0 {launch|doctor|drive|cleanup|all}" >&2
    exit 2
    ;;
esac
