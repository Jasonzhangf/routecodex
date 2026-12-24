#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SKILL_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
ROOT="$(cd "$SKILL_DIR/../../.." && pwd)"

CONTROL_ROOT="${APPSDK_VERIFY_CONTROL_ROOT:-$ROOT/.appsdk-control/verification/routecodex}"
EVIDENCE_ROOT="$CONTROL_ROOT/evidence"
RUN_BASE="$CONTROL_ROOT/runs"

usage() {
  cat <<'EOF'
Usage:
  verify-routecodex.sh launch
  verify-routecodex.sh doctor
  verify-routecodex.sh drive <config-validation|server-health|chat-forwarding|all>
  verify-routecodex.sh cleanup
  verify-routecodex.sh all

Environment:
  VERIFY_RUN_ID                 Reuse an existing isolated run.
  VERIFY_RCCV3_BIN              Explicit rccv3 binary path.
  APPSDK_VERIFY_CONTROL_ROOT    Override evidence/run storage root.
EOF
}

resolve_bin() {
  if [ -n "${VERIFY_RCCV3_BIN:-}" ]; then
    printf '%s\n' "$VERIFY_RCCV3_BIN"
    return 0
  fi
  for candidate in "$ROOT/v3/target/release/rccv3" "$ROOT/v3/target/debug/rccv3"; do
    if [ -x "$candidate" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  command -v rccv3
}

pick_port() {
  python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
}

port_open() {
  python3 - "$1" <<'PY'
import socket, sys
s = socket.socket()
s.settimeout(0.2)
rc = s.connect_ex(("127.0.0.1", int(sys.argv[1])))
s.close()
sys.exit(0 if rc == 0 else 1)
PY
}

current_run_id() {
  if [ -n "${VERIFY_RUN_ID:-}" ]; then
    printf '%s\n' "$VERIFY_RUN_ID"
    return 0
  fi
  if [ -f "$RUN_BASE/latest" ]; then
    cat "$RUN_BASE/latest"
    return 0
  fi
  echo "No active verification run; run launch first." >&2
  return 1
}

run_json_field() {
  python3 - "$1" "$2" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    print(json.load(f)[sys.argv[2]])
PY
}

load_run() {
  RUN_ID="$(current_run_id)"
  RUN_DIR="$RUN_BASE/$RUN_ID"
  RUN_JSON="$RUN_DIR/run.json"
  if [ ! -f "$RUN_JSON" ]; then
    echo "Missing run metadata: $RUN_JSON" >&2
    exit 1
  fi
  EVIDENCE_DIR="$(run_json_field "$RUN_JSON" evidence_dir)"
  CONFIG="$(run_json_field "$RUN_JSON" config)"
  HOME_DIR="$(run_json_field "$RUN_JSON" home_dir)"
  STATE_DIR="$(run_json_field "$RUN_JSON" state_dir)"
  BIN="$(run_json_field "$RUN_JSON" binary)"
  PORT="$(run_json_field "$RUN_JSON" port)"
  MOCK_PORT="$(run_json_field "$RUN_JSON" mock_port)"
  MOCK_PID="$(run_json_field "$RUN_JSON" mock_pid)"
  MOCK_LOG="$(run_json_field "$RUN_JSON" mock_log)"
  SERVER_PID="$(run_json_field "$RUN_JSON" server_pid)"
}

write_run_json() {
  python3 - "$@" <<'PY'
import json, sys
keys = [
    "path", "run_id", "run_dir", "evidence_dir", "config", "home_dir",
    "state_dir", "binary", "port", "mock_port", "mock_pid", "mock_log",
    "server_pid",
]
values = dict(zip(keys, sys.argv[1:]))
path = values.pop("path")
values["port"] = int(values["port"])
values["mock_port"] = int(values["mock_port"])
values["mock_pid"] = int(values["mock_pid"])
values["server_pid"] = int(values["server_pid"]) if values["server_pid"] else 0
with open(path, "w", encoding="utf-8") as f:
    json.dump(values, f, ensure_ascii=False, indent=2)
PY
}

capture_cmd() {
  local prefix="$1"
  shift
  set +e
  "$@" >"$prefix.stdout" 2>"$prefix.stderr"
  local code=$?
  set -e
  printf '%s\n' "$code" >"$prefix.exit"
  return "$code"
}

env_rccv3() {
  env HOME="$HOME_DIR" ROUTECODEX_V3_STATE_DIR="$STATE_DIR" "$BIN" "$@"
}

cmd_launch() {
  RUN_ID="${VERIFY_RUN_ID:-$(date +%Y%m%dT%H%M%S)-$$}"
  RUN_DIR="$RUN_BASE/$RUN_ID"
  EVIDENCE_DIR="$EVIDENCE_ROOT/$RUN_ID"
  RUN_JSON="$RUN_DIR/run.json"
  CONFIG="$RUN_DIR/home/config.toml"
  HOME_DIR="$RUN_DIR/home"
  STATE_DIR="$RUN_DIR/state"
  BIN="$(resolve_bin)"
  PORT="$(pick_port)"
  MOCK_PORT="$(pick_port)"
  MOCK_LOG="$RUN_DIR/mock-requests.jsonl"

  if [ -e "$RUN_DIR" ]; then
    echo "Run already exists: $RUN_DIR" >&2
    exit 1
  fi
  if [ ! -x "$BIN" ]; then
    echo "rccv3 binary is not executable: $BIN" >&2
    exit 1
  fi

  mkdir -p "$HOME_DIR/provider/p1" "$STATE_DIR" "$EVIDENCE_DIR/launch" "$EVIDENCE_DIR/cleanup"

  cat >"$RUN_DIR/mock_upstream.py" <<'PY'
import http.server
import json
import signal
import sys

port = int(sys.argv[1])
log_path = sys.argv[2]

def stop_mock(*_args):
    sys.exit(0)

signal.signal(signal.SIGTERM, stop_mock)
signal.signal(signal.SIGINT, stop_mock)

class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("content-length", "0"))
        raw = self.rfile.read(length)
        with open(log_path, "a", encoding="utf-8") as f:
            f.write(json.dumps({"path": self.path, "body": raw.decode("utf-8", "replace")}, ensure_ascii=False) + "\n")
        body = json.dumps({
            "id": "chatcmpl-verify",
            "object": "chat.completion",
            "created": 0,
            "model": "m1",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "VERIFY_OK"},
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
        }).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass

http.server.HTTPServer(("127.0.0.1", port), Handler).serve_forever()
PY

  python3 "$RUN_DIR/mock_upstream.py" "$MOCK_PORT" "$MOCK_LOG" >"$EVIDENCE_DIR/launch/mock.stdout" 2>"$EVIDENCE_DIR/launch/mock.stderr" &
  MOCK_PID=$!
  disown "$MOCK_PID" 2>/dev/null || true
  sleep 0.3

  cat >"$HOME_DIR/provider/p1/config.v2.toml" <<EOF
version = "2.0.0"
providerId = "p1"

[provider]
id = "p1"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:$MOCK_PORT/v1"
defaultModel = "m1"

[provider.auth]
type = "apikey"
apiKey = "test"

[provider.models."m1"]
supportsStreaming = true
EOF

  if ! capture_cmd "$EVIDENCE_DIR/launch/init" env HOME="$HOME_DIR" "$BIN" init --config "$CONFIG" --provider p1 --port "$PORT"; then
    kill "$MOCK_PID" 2>/dev/null || true
    echo "Launch failed: rccv3 init failed" >&2
    exit 1
  fi
  if ! capture_cmd "$EVIDENCE_DIR/launch/config-check" env_rccv3 config check -c "$CONFIG"; then
    kill "$MOCK_PID" 2>/dev/null || true
    echo "Launch failed: config check failed" >&2
    exit 1
  fi
  if ! capture_cmd "$EVIDENCE_DIR/launch/server-start" env_rccv3 server start --config "$CONFIG"; then
    kill "$MOCK_PID" 2>/dev/null || true
    echo "Launch failed: server start failed" >&2
    exit 1
  fi

  local healthy=0
  for _ in $(seq 1 40); do
    if curl -fsS --max-time 1 "http://127.0.0.1:$PORT/health" >/dev/null 2>&1; then
      healthy=1
      break
    fi
    sleep 0.25
  done
  if [ "$healthy" -ne 1 ]; then
    env_rccv3 server stop --config "$CONFIG" >/dev/null 2>&1 || true
    kill "$MOCK_PID" 2>/dev/null || true
    echo "Launch failed: health not ready on port $PORT" >&2
    exit 1
  fi

  SERVER_PID="$(lsof -tiTCP:"$PORT" -sTCP:LISTEN 2>/dev/null | head -1 || true)"
  write_run_json "$RUN_JSON" "$RUN_ID" "$RUN_DIR" "$EVIDENCE_DIR" "$CONFIG" "$HOME_DIR" "$STATE_DIR" "$BIN" "$PORT" "$MOCK_PORT" "$MOCK_PID" "$MOCK_LOG" "${SERVER_PID:-}"
  printf '%s\n' "$RUN_ID" >"$RUN_BASE/latest"

  echo "run_id=$RUN_ID"
  echo "port=$PORT"
  echo "mock_port=$MOCK_PORT"
  echo "evidence_dir=$EVIDENCE_DIR"
}

cmd_doctor() {
  load_run
  local failed=0
  check() {
    local label="$1"
    shift
    if "$@"; then
      echo "ok: $label"
    else
      echo "FAIL: $label" >&2
      failed=1
    fi
  }

  check "binary executable: $BIN" test -x "$BIN"
  check "config exists: $CONFIG" test -f "$CONFIG"
  check "mock upstream pid alive: $MOCK_PID" kill -0 "$MOCK_PID"
  check "evidence dir writable: $EVIDENCE_DIR" test -w "$EVIDENCE_DIR"
  check "config check passes" env_rccv3 config check -c "$CONFIG"

  local health_json
  if health_json="$(curl -fsS --max-time 3 "http://127.0.0.1:$PORT/health" 2>/dev/null)"; then
    echo "ok: health endpoint reachable"
    if python3 - "$health_json" "$PORT" <<'PY'
import json, sys
data = json.loads(sys.argv[1])
assert data.get("status") == "ok", data
assert int(data.get("port")) == int(sys.argv[2]), data
PY
    then
      echo "ok: health identity matches port $PORT"
    else
      echo "FAIL: health payload does not match isolated port $PORT" >&2
      failed=1
    fi
  else
    echo "FAIL: health endpoint unreachable on $PORT" >&2
    failed=1
  fi

  if [ "$failed" -ne 0 ]; then
    return 1
  fi
}

drive_config_validation() {
  local dir="$EVIDENCE_DIR/config-validation"
  mkdir -p "$dir"
  capture_cmd "$dir/valid" env_rccv3 config check -c "$CONFIG"

  local invalid="$RUN_DIR/invalid.toml"
  printf 'version = 1\n' >"$invalid"
  set +e
  env_rccv3 config check -c "$invalid" >"$dir/invalid.stdout" 2>"$dir/invalid.stderr"
  local invalid_code=$?
  set -e
  printf '%s\n' "$invalid_code" >"$dir/invalid.exit"
  if [ "$invalid_code" -eq 0 ]; then
    echo "config validation accepted invalid config" >&2
    return 1
  fi
  printf 'valid_exit=0\ninvalid_exit=%s\n' "$invalid_code" >"$dir/result.txt"
  echo "config-validation=verified"
}

drive_server_health() {
  local dir="$EVIDENCE_DIR/server-health"
  mkdir -p "$dir"
  local code
  code="$(curl -sS --max-time 3 -D "$dir/headers.txt" -o "$dir/health.json" -w '%{http_code}' "http://127.0.0.1:$PORT/health")"
  printf '%s\n' "$code" >"$dir/http_code.txt"
  if [ "$code" != "200" ]; then
    echo "health returned HTTP $code" >&2
    return 1
  fi
  python3 - "$dir/health.json" "$PORT" >"$dir/result.txt" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
assert data.get("status") == "ok", data
assert int(data.get("port")) == int(sys.argv[2]), data
print("status=ok")
print("port=%s" % data["port"])
print("server_id=%s" % data.get("server_id"))
PY
  capture_cmd "$dir/status" env_rccv3 server status --config "$CONFIG"
  echo "server-health=verified"
}

drive_chat_forwarding() {
  local dir="$EVIDENCE_DIR/chat-forwarding"
  mkdir -p "$dir"
  local request="$RUN_DIR/chat-request.json"
  cat >"$request" <<'JSON'
{"model":"p1.m1","messages":[{"role":"user","content":"ping"}],"stream":false}
JSON
  local code
  code="$(curl -sS --max-time 5 -D "$dir/headers.txt" -o "$dir/response.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$request" \
    "http://127.0.0.1:$PORT/v1/chat/completions")"
  printf '%s\n' "$code" >"$dir/http_code.txt"
  if [ "$code" != "200" ]; then
    echo "chat forwarding returned HTTP $code" >&2
    return 1
  fi
  python3 - "$dir/response.json" >"$dir/result.txt" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
content = data["choices"][0]["message"]["content"]
assert content == "VERIFY_OK", data
print("response=VERIFY_OK")
print("model=%s" % data.get("model"))
PY
  if [ ! -s "$MOCK_LOG" ]; then
    echo "mock upstream did not record a request" >&2
    return 1
  fi
  cp "$MOCK_LOG" "$dir/mock-requests.jsonl"
  python3 - "$dir/mock-requests.jsonl" >"$dir/upstream-result.txt" <<'PY'
import json, sys
lines = [json.loads(line) for line in open(sys.argv[1], encoding="utf-8") if line.strip()]
assert lines, "no upstream request captured"
assert any("ping" in (entry.get("body") or "") for entry in lines), lines
print("upstream_requests=%d" % len(lines))
print("body_contains_ping=true")
PY
  echo "chat-forwarding=verified"
}

cmd_drive() {
  load_run
  local feature="${1:-}"
  case "$feature" in
    config-validation) drive_config_validation ;;
    server-health) drive_server_health ;;
    chat-forwarding) drive_chat_forwarding ;;
    all)
      drive_config_validation
      drive_server_health
      drive_chat_forwarding
      ;;
    *)
      echo "Unknown or missing feature: $feature" >&2
      usage >&2
      return 1
      ;;
  esac
}

cmd_cleanup() {
  load_run
  local dir="$EVIDENCE_DIR/cleanup"
  mkdir -p "$dir"

  set +e
  env_rccv3 server stop --config "$CONFIG" >"$dir/server-stop.stdout" 2>"$dir/server-stop.stderr"
  local stop_code=$?
  set -e
  printf '%s\n' "$stop_code" >"$dir/server-stop.exit"

  for _ in $(seq 1 20); do
    if ! port_open "$PORT"; then
      break
    fi
    sleep 0.25
  done
  if port_open "$PORT" && [ -n "${SERVER_PID:-}" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
    kill -TERM "$SERVER_PID" 2>/dev/null || true
    for _ in $(seq 1 10); do
      if ! kill -0 "$SERVER_PID" 2>/dev/null; then
        break
      fi
      sleep 0.1
    done
    if kill -0 "$SERVER_PID" 2>/dev/null; then
      kill -KILL "$SERVER_PID" 2>/dev/null || true
      sleep 0.2
    fi
  fi

  if kill -0 "$MOCK_PID" 2>/dev/null; then
    kill -TERM "$MOCK_PID" 2>/dev/null || true
    for _ in $(seq 1 10); do
      if ! kill -0 "$MOCK_PID" 2>/dev/null; then
        break
      fi
      sleep 0.1
    done
    if kill -0 "$MOCK_PID" 2>/dev/null; then
      kill -KILL "$MOCK_PID" 2>/dev/null || true
      sleep 0.2
    fi
  fi
  printf 'server_pid=%s\nmock_pid=%s\n' "${SERVER_PID:-0}" "$MOCK_PID" >"$dir/stopped-pids.txt"

  local leaked=0
  if port_open "$PORT"; then
    echo "FAIL: server port still open: $PORT" >&2
    leaked=1
  fi
  if port_open "$MOCK_PORT"; then
    echo "FAIL: mock port still open: $MOCK_PORT" >&2
    leaked=1
  fi
  if kill -0 "$MOCK_PID" 2>/dev/null; then
    echo "FAIL: mock process still alive: $MOCK_PID" >&2
    leaked=1
  fi
  if [ "$leaked" -ne 0 ]; then
    return 1
  fi

  cp "$RUN_JSON" "$dir/run.json"
  case "$RUN_DIR" in
    "$RUN_BASE"/*) rm -rf "$RUN_DIR" ;;
    *)
      echo "Refusing to remove unexpected run directory: $RUN_DIR" >&2
      return 1
      ;;
  esac
  if [ -f "$RUN_BASE/latest" ] && [ "$(cat "$RUN_BASE/latest")" = "$RUN_ID" ]; then
    rm -f "$RUN_BASE/latest"
  fi

  test -d "$EVIDENCE_DIR"
  test -f "$dir/run.json"
  echo "cleanup=clean"
  echo "evidence_survived=$EVIDENCE_DIR"
}

cmd_all() {
  cmd_launch
  RUN_ID="$(cat "$RUN_BASE/latest")"
  export VERIFY_RUN_ID="$RUN_ID"
  cmd_doctor
  cmd_drive all
  cmd_cleanup
}

case "${1:-}" in
  launch) cmd_launch ;;
  doctor) cmd_doctor ;;
  drive) shift; cmd_drive "${1:-}" ;;
  cleanup) cmd_cleanup ;;
  all) cmd_all ;;
  *) usage >&2; exit 1 ;;
esac