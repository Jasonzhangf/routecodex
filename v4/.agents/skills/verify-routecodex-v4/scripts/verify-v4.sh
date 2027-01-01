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

  cat > "${SCRATCH_DIR}/oauth.toml" <<'EOF'
version = 2

[providers.p1]
protocol = "openai-chat"
base_url = "https://example.invalid/v1"
models = ["m1"]

[providers.p1.auth]
type = "oauth"
[[providers.p1.auth.entries]]
alias = "o1"
token_file = "/nonexistent/token.json"

[servers.main]
enabled = true
bind = "127.0.0.1"
port = 14444
endpoints = ["openai-chat"]

[servers.main.routes.default]
tiers = [[{ provider = "p1", model = "m1" }]]
EOF

  cat > "${SCRATCH_DIR}/bad-protocol.toml" <<'EOF'
version = 2

[providers.p1]
protocol = "openai-chat"
base_url = "https://example.invalid/v1"
models = ["m1"]

[providers.p1.auth]
type = "api_key"
[[providers.p1.auth.entries]]
alias = "k1"
env = "DUMMY_KEY"

[servers.main]
enabled = true
bind = "127.0.0.1"
port = 14444
endpoints = ["unknown-proto"]

[servers.main.routes.default]
tiers = [[{ provider = "p1", model = "m1" }]]
EOF

  cat > "${SCRATCH_DIR}/missing-default.toml" <<'EOF'
version = 2

[providers.p1]
protocol = "openai-chat"
base_url = "https://example.invalid/v1"
models = ["m1"]

[providers.p1.auth]
type = "api_key"
[[providers.p1.auth.entries]]
alias = "k1"
env = "DUMMY_KEY"

[servers.main]
enabled = true
bind = "127.0.0.1"
port = 14444
endpoints = ["openai-chat"]
EOF
}

run_expect() {
  local name="$1"
  local expect_rc="$2"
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
assert data["object_count"] == 10, f"expected 10 objects, got {data}"
assert len(data["objects"]) == 10
' "${EVIDENCE_DIR}/ontology-inspect.stdout"

  python3 -c '
import json, sys
summary = {
    "run_id": sys.argv[1],
    "status": "pass",
    "checks": ["config-valid", "config-oauth-rejected", "config-bad-protocol", "config-missing-default", "ontology-inspect"],
}
json.dump(summary, open(sys.argv[2], "w"), indent=2)
' "${RUN_ID}" "${EVIDENCE_DIR}/summary.json"
}

do_cleanup() {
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
