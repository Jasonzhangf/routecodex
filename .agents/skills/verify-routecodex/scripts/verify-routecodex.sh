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
  verify-routecodex.sh drive <config-validation|server-health|chat-forwarding|protocol-matrix|error-failover|tool-harvest|managed-restart|all>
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
  for candidate in \
    "$ROOT/v3/dist/bin/rccv3" \
    "$ROOT/v3/target/release/rccv3" \
    "$ROOT/v3/target/debug/rccv3"; do
    if [ -x "$candidate" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  command -v rccv3
}

pick_distinct_ports() {
  python3 -I - <<'PY'
import socket
sockets = []
ports = []
for _ in range(3):
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    sockets.append(s)
    ports.append(str(s.getsockname()[1]))
for s in sockets:
    s.close()
print(" ".join(ports))
PY
}

port_open() {
  python3 -I - "$1" <<'PY'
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
  python3 -I - "$1" "$2" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    print(json.load(f).get(sys.argv[2], ""))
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
  ADMIN_PORT="$(run_json_field "$RUN_JSON" admin_port)"
  MOCK_PORT="$(run_json_field "$RUN_JSON" mock_port)"
  MOCK_PID="$(run_json_field "$RUN_JSON" mock_pid)"
  MOCK_LOG="$(run_json_field "$RUN_JSON" mock_log)"
  SERVER_PID="$(run_json_field "$RUN_JSON" server_pid)"
}

write_run_json() {
  python3 -I - "$@" <<'PY'
import json, sys
keys = [
    "path", "run_id", "run_dir", "evidence_dir", "config", "home_dir",
    "state_dir", "binary", "binary_version", "port", "admin_port",
    "mock_port", "mock_pid", "mock_log", "server_pid",
]
values = dict(zip(keys, sys.argv[1:]))
path = values.pop("path")
for int_key in ("port", "admin_port", "mock_port", "mock_pid"):
    values[int_key] = int(values[int_key])
values["server_pid"] = int(values["server_pid"]) if values["server_pid"] else 0
with open(path, "w", encoding="utf-8") as f:
    json.dump(values, f, ensure_ascii=False, indent=2)
PY
}

update_server_pid() {
  local new_pid="$1"
  python3 -I - "$RUN_JSON" "$new_pid" <<'PY'
import json, sys
path, pid = sys.argv[1], int(sys.argv[2]) if sys.argv[2] else 0
with open(path, encoding="utf-8") as f:
    data = json.load(f)
data["server_pid"] = pid
with open(path, "w", encoding="utf-8") as f:
    json.dump(data, f, ensure_ascii=False, indent=2)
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
  env \
    HOME="$HOME_DIR" \
    ROUTECODEX_V3_STATE_DIR="$STATE_DIR" \
    ROUTECODEX_V3_ADMIN_BIND="127.0.0.1:$ADMIN_PORT" \
    "$BIN" "$@"
}

write_provider_toml() {
  local dir="$1"
  local pid="$2"
  local token="$3"
  local mock_port="$4"
  mkdir -p "$dir"
  cat >"$dir/config.v2.toml" <<EOF
version = "2.0.0"
providerId = "$pid"

[provider]
id = "$pid"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:$mock_port/v1"
defaultModel = "m1"
compatibilityProfile = "chat:glm"

[provider.auth]
type = "apikey"
apiKey = "$token"

[provider.models."m1"]
wireName = "m1"
capabilities = ["text", "tools", "reasoning", "multimodal", "vision"]
supportsStreaming = true
EOF
}

cmd_launch() {
  RUN_ID="${VERIFY_RUN_ID:-$(date +%Y%m%dT%H%M%S)-$$}"
  RUN_DIR="$RUN_BASE/$RUN_ID"
  EVIDENCE_DIR="$EVIDENCE_ROOT/$RUN_ID"
  RUN_JSON="$RUN_DIR/run.json"
  HOME_DIR="$RUN_DIR/home"
  CONFIG="$HOME_DIR/config.toml"
  STATE_DIR="$RUN_DIR/state"
  BIN="$(resolve_bin)"
  read -r PORT ADMIN_PORT MOCK_PORT <<<"$(pick_distinct_ports)"
  MOCK_LOG="$RUN_DIR/mock-requests.jsonl"

  if [ -e "$RUN_DIR" ]; then
    echo "Run already exists: $RUN_DIR" >&2
    exit 1
  fi
  if [ ! -x "$BIN" ]; then
    echo "rccv3 binary is not executable: $BIN" >&2
    exit 1
  fi

  mkdir -p "$HOME_DIR/provider" "$STATE_DIR" "$EVIDENCE_DIR/launch" "$EVIDENCE_DIR/cleanup"

  BIN_VERSION="$("$BIN" --version 2>/dev/null | tr '\n' ' ' | sed 's/[[:space:]]*$//' || echo unknown)"
  printf 'binary=%s\nversion=%s\n' "$BIN" "$BIN_VERSION" >"$EVIDENCE_DIR/launch/binary-identity.txt"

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

def extract_prompt_text(payload):
    chunks = []
    for msg in payload.get("messages") or []:
        content = msg.get("content")
        if isinstance(content, str):
            chunks.append(content)
        elif isinstance(content, list):
            for item in content:
                if isinstance(item, dict) and isinstance(item.get("text"), str):
                    chunks.append(item["text"])
    return "\n".join(chunks)

class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("content-length", "0"))
        raw = self.rfile.read(length)
        raw_text = raw.decode("utf-8", "replace")
        auth = self.headers.get("authorization", "")
        try:
            payload = json.loads(raw_text) if raw_text.strip() else {}
        except Exception:
            payload = {}
        is_stream = bool(payload.get("stream"))
        prompt = extract_prompt_text(payload)
        provider_tag = "p2" if "token-p2" in auth else ("p1" if "token-p1" in auth else "unknown")

        with open(log_path, "a", encoding="utf-8") as f:
            f.write(json.dumps({
                "path": self.path,
                "provider": provider_tag,
                "auth": auth,
                "stream": is_stream,
                "prompt": prompt,
                "body": raw_text,
            }, ensure_ascii=False) + "\n")

        if "ALL_FAIL_429" in prompt:
            err = json.dumps({
                "error": {
                    "message": f"rate_limit_from_{provider_tag}",
                    "type": "rate_limit_error",
                    "code": "rate_limit_exceeded",
                }
            }).encode("utf-8")
            self.send_response(429)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(err)))
            self.end_headers()
            self.wfile.write(err)
            return

        if "FAILOVER_500" in prompt and provider_tag == "p1":
            err = json.dumps({
                "error": {"message": "p1_upstream_500", "type": "server_error"}
            }).encode("utf-8")
            self.send_response(500)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(err)))
            self.end_headers()
            self.wfile.write(err)
            return

        reasoning_text = ""
        if "EMPTY_BODY_SWITCH" in prompt and provider_tag == "p1":
            content_text = ""
        elif "FAILOVER_500" in prompt and provider_tag == "p2":
            content_text = "FAILOVER_RECOVERED_BY_P2"
        elif "EMPTY_BODY_SWITCH" in prompt and provider_tag == "p2":
            content_text = "EMPTY_RECOVERED_BY_P2"
        elif "HARVEST_TOOL" in prompt:
            content_text = ""
            reasoning_text = (
                "Checking file.\n"
                "<tool_call><invoke name=\"read_file\">"
                "<parameter name=\"path\">README.md</parameter>"
                "</invoke></tool_call>"
            )
        else:
            content_text = "VERIFY_OK"

        if is_stream:
            frames = [
                {
                    "id": "chatcmpl-verify-sse",
                    "object": "chat.completion.chunk",
                    "created": 0,
                    "model": "m1",
                    "choices": [{"index": 0, "delta": {"role": "assistant", "content": content_text}, "finish_reason": None}],
                },
                {
                    "id": "chatcmpl-verify-sse",
                    "object": "chat.completion.chunk",
                    "created": 0,
                    "model": "m1",
                    "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
                },
            ]
            sse_bytes = (
                "".join(f"data: {json.dumps(frame, ensure_ascii=False)}\n\n" for frame in frames)
                + "data: [DONE]\n\n"
            ).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Cache-Control", "no-cache")
            self.send_header("Content-Length", str(len(sse_bytes)))
            self.end_headers()
            self.wfile.write(sse_bytes)
            return

        message = {"role": "assistant", "content": content_text}
        if reasoning_text:
            message["reasoning_content"] = reasoning_text
        body = json.dumps({
            "id": f"chatcmpl-verify-{provider_tag}",
            "object": "chat.completion",
            "created": 0,
            "model": "m1",
            "choices": [{
                "index": 0,
                "message": message,
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
        }, ensure_ascii=False).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass

http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
PY

  python3 -I "$RUN_DIR/mock_upstream.py" "$MOCK_PORT" "$MOCK_LOG" \
    >"$EVIDENCE_DIR/launch/mock.stdout" 2>"$EVIDENCE_DIR/launch/mock.stderr" &
  MOCK_PID=$!
  disown "$MOCK_PID" 2>/dev/null || true
  sleep 0.3

  write_provider_toml "$HOME_DIR/provider/p1" "p1" "token-p1" "$MOCK_PORT"
  write_provider_toml "$HOME_DIR/provider/p2" "p2" "token-p2" "$MOCK_PORT"

  # First verify `rccv3 init` public CLI works in isolated HOME, then author the
  # full 4-protocol + 2-tier failover V3 config on the isolated listener.
  if ! capture_cmd "$EVIDENCE_DIR/launch/init" env HOME="$HOME_DIR" "$BIN" init --config "$CONFIG" --provider p1 --port "$PORT"; then
    kill "$MOCK_PID" 2>/dev/null || true
    echo "Launch failed: rccv3 init failed" >&2
    exit 1
  fi

  cat >"$CONFIG" <<EOF
version = 3

[servers.verify_isolated]
bind = "127.0.0.1"
port = $PORT
endpoints = ["openai_chat", "responses", "anthropic", "gemini"]

[servers.verify_isolated.routes.default]
tiers = [
  [{ use = "p1/m1" }],
  [{ use = "p2/m1" }]
]
EOF
  cp "$CONFIG" "$EVIDENCE_DIR/launch/config.toml"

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
  write_run_json "$RUN_JSON" "$RUN_ID" "$RUN_DIR" "$EVIDENCE_DIR" "$CONFIG" "$HOME_DIR" "$STATE_DIR" "$BIN" "$BIN_VERSION" "$PORT" "$ADMIN_PORT" "$MOCK_PORT" "$MOCK_PID" "$MOCK_LOG" "${SERVER_PID:-}"
  printf '%s\n' "$RUN_ID" >"$RUN_BASE/latest"

  echo "run_id=$RUN_ID"
  echo "binary=$BIN ($BIN_VERSION)"
  echo "port=$PORT"
  echo "admin_port=$ADMIN_PORT"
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
    if python3 -I - "$health_json" "$PORT" <<'PY'
import json, sys
data = json.loads(sys.argv[1])
assert data.get("status") == "ok", data
assert int(data.get("port")) == int(sys.argv[2]), data
assert data.get("server_id") == "verify_isolated", data
PY
    then
      echo "ok: health identity matches verify_isolated@$PORT"
    else
      echo "FAIL: health payload does not match verify_isolated@$PORT" >&2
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
  local inspect_code
  inspect_code="$(curl -sS --max-time 3 -o "$dir/dagpipe-inspect.json" -w '%{http_code}' "http://127.0.0.1:$PORT/_routecodex/dagpipe/inspect")"
  printf '%s\n' "$inspect_code" >"$dir/inspect_http_code.txt"
  if [ "$inspect_code" != "200" ]; then
    echo "dagpipe inspect returned HTTP $inspect_code" >&2
    return 1
  fi
  python3 -I - "$dir/health.json" "$dir/dagpipe-inspect.json" "$PORT" >"$dir/result.txt" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
inspect_data = json.load(open(sys.argv[2], encoding="utf-8"))
assert data.get("status") == "ok", data
assert int(data.get("port")) == int(sys.argv[3]), data
assert data.get("server_id") == "verify_isolated", data
chains = inspect_data.get("native_chip_chains") or []
assert len(chains) > 0, inspect_data
print("status=ok")
print("port=%s" % data["port"])
print("server_id=%s" % data.get("server_id"))
print("native_chip_chains=%d" % len(chains))
PY
  capture_cmd "$dir/status" env_rccv3 server status --config "$CONFIG"
  echo "server-health=verified"
}

drive_chat_forwarding() {
  local dir="$EVIDENCE_DIR/chat-forwarding"
  mkdir -p "$dir"

  # 1. Non-streaming JSON
  local req_json="$RUN_DIR/chat-request.json"
  cat >"$req_json" <<'JSON'
{"model":"m1","messages":[{"role":"user","content":"ping-json"}],"stream":false}
JSON
  local code
  code="$(curl -sS --max-time 5 -D "$dir/headers.txt" -o "$dir/response.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$req_json" \
    "http://127.0.0.1:$PORT/v1/chat/completions")"
  printf '%s\n' "$code" >"$dir/http_code.txt"
  if [ "$code" != "200" ]; then
    echo "chat JSON forwarding returned HTTP $code" >&2
    return 1
  fi

  # 2. Streaming SSE
  local req_sse="$RUN_DIR/chat-sse-request.json"
  cat >"$req_sse" <<'JSON'
{"model":"m1","messages":[{"role":"user","content":"ping-sse"}],"stream":true}
JSON
  local sse_code
  sse_code="$(curl -sS -N --max-time 5 -D "$dir/sse-headers.txt" -o "$dir/response.sse" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$req_sse" \
    "http://127.0.0.1:$PORT/v1/chat/completions")"
  printf '%s\n' "$sse_code" >"$dir/sse_http_code.txt"
  if [ "$sse_code" != "200" ]; then
    echo "chat SSE forwarding returned HTTP $sse_code" >&2
    return 1
  fi

  python3 -I - "$dir/response.json" "$dir/response.sse" >"$dir/result.txt" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
content = data["choices"][0]["message"]["content"]
assert content == "VERIFY_OK", data
sse_text = open(sys.argv[2], encoding="utf-8").read()
assert "VERIFY_OK" in sse_text, sse_text
assert "[DONE]" in sse_text, sse_text
print("json_response=VERIFY_OK")
print("sse_contains_verify_ok=true")
print("sse_terminated_done=true")
PY

  cp "$MOCK_LOG" "$dir/mock-requests.jsonl"
  python3 -I - "$dir/mock-requests.jsonl" >"$dir/upstream-result.txt" <<'PY'
import json, sys
lines = [json.loads(line) for line in open(sys.argv[1], encoding="utf-8") if line.strip()]
assert any("ping-json" in (e.get("body") or "") for e in lines), lines
assert any("ping-sse" in (e.get("body") or "") and e.get("stream") is True for e in lines), lines
print("upstream_requests=%d" % len(lines))
print("json_and_sse_captured=true")
PY
  echo "chat-forwarding=verified"
}

drive_protocol_matrix() {
  local dir="$EVIDENCE_DIR/protocol-matrix"
  mkdir -p "$dir"

  # 1. OpenAI Responses JSON (/v1/responses)
  local resp_req="$RUN_DIR/responses-json.json"
  cat >"$resp_req" <<'JSON'
{"model":"m1","input":"ping-responses-json","stream":false}
JSON
  local resp_code
  resp_code="$(curl -sS --max-time 5 -o "$dir/responses.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$resp_req" \
    "http://127.0.0.1:$PORT/v1/responses")"
  printf '%s\n' "$resp_code" >"$dir/responses_http_code.txt"
  if [ "$resp_code" != "200" ]; then
    echo "Responses JSON returned HTTP $resp_code" >&2
    return 1
  fi

  # 2. OpenAI Responses SSE (/v1/responses stream=true)
  local resp_sse_req="$RUN_DIR/responses-sse.json"
  cat >"$resp_sse_req" <<'JSON'
{"model":"m1","input":"ping-responses-sse","stream":true}
JSON
  local resp_sse_code
  resp_sse_code="$(curl -sS -N --max-time 5 -o "$dir/responses.sse" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$resp_sse_req" \
    "http://127.0.0.1:$PORT/v1/responses")"
  printf '%s\n' "$resp_sse_code" >"$dir/responses_sse_http_code.txt"
  if [ "$resp_sse_code" != "200" ]; then
    echo "Responses SSE returned HTTP $resp_sse_code" >&2
    return 1
  fi

  # 3. Anthropic Messages (/v1/messages)
  local anth_req="$RUN_DIR/anthropic.json"
  cat >"$anth_req" <<'JSON'
{"model":"m1","max_tokens":64,"messages":[{"role":"user","content":"ping-anthropic"}],"stream":false}
JSON
  local anth_code
  anth_code="$(curl -sS --max-time 5 -o "$dir/anthropic.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' -H 'anthropic-version: 2023-06-01' \
    --data-binary @"$anth_req" \
    "http://127.0.0.1:$PORT/v1/messages")"
  printf '%s\n' "$anth_code" >"$dir/anthropic_http_code.txt"
  if [ "$anth_code" != "200" ]; then
    echo "Anthropic Messages returned HTTP $anth_code" >&2
    return 1
  fi

  # 4. Gemini GenerateContent (/v1beta/models/m1:generateContent)
  local gem_req="$RUN_DIR/gemini.json"
  cat >"$gem_req" <<'JSON'
{"contents":[{"role":"user","parts":[{"text":"ping-gemini"}]}]}
JSON
  local gem_code
  gem_code="$(curl -sS --max-time 5 -o "$dir/gemini.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$gem_req" \
    "http://127.0.0.1:$PORT/v1beta/models/m1:generateContent")"
  printf '%s\n' "$gem_code" >"$dir/gemini_http_code.txt"
  if [ "$gem_code" != "200" ]; then
    echo "Gemini generateContent returned HTTP $gem_code" >&2
    return 1
  fi

  python3 -I - "$dir/responses.json" "$dir/responses.sse" "$dir/anthropic.json" "$dir/gemini.json" >"$dir/result.txt" <<'PY'
import json, sys
resp_json = json.load(open(sys.argv[1], encoding="utf-8"))
resp_sse = open(sys.argv[2], encoding="utf-8").read()
anth_json = json.load(open(sys.argv[3], encoding="utf-8"))
gem_json = json.load(open(sys.argv[4], encoding="utf-8"))

assert "VERIFY_OK" in json.dumps(resp_json), resp_json
assert "VERIFY_OK" in resp_sse and "response.completed" in resp_sse, resp_sse
assert any(b.get("text") == "VERIFY_OK" for b in (anth_json.get("content") or [])), anth_json
gem_parts = gem_json["candidates"][0]["content"]["parts"]
assert any(p.get("text") == "VERIFY_OK" for p in gem_parts), gem_json

print("responses_json=VERIFY_OK")
print("responses_sse=response.completed")
print("anthropic_messages=VERIFY_OK")
print("gemini_generate_content=VERIFY_OK")
PY
  cp "$MOCK_LOG" "$dir/mock-requests.jsonl"
  echo "protocol-matrix=verified"
}

drive_error_failover() {
  local dir="$EVIDENCE_DIR/error-failover"
  mkdir -p "$dir"

  # 1. Non-final provider HTTP 500 -> transparent failover p1 -> p2
  local f500_req="$RUN_DIR/failover-500.json"
  cat >"$f500_req" <<'JSON'
{"model":"m1","messages":[{"role":"user","content":"FAILOVER_500"}],"stream":false}
JSON
  local f500_code
  f500_code="$(curl -sS --max-time 5 -o "$dir/failover-500-response.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$f500_req" \
    "http://127.0.0.1:$PORT/v1/chat/completions")"
  printf '%s\n' "$f500_code" >"$dir/failover_500_http_code.txt"
  if [ "$f500_code" != "200" ]; then
    echo "Provider 500 failover returned HTTP $f500_code instead of 200" >&2
    return 1
  fi

  # 2. Empty upstream 200 body -> classified as internal 502 and switched p1 -> p2
  local empty_req="$RUN_DIR/failover-empty.json"
  cat >"$empty_req" <<'JSON'
{"model":"m1","messages":[{"role":"user","content":"EMPTY_BODY_SWITCH"}],"stream":false}
JSON
  local empty_code
  empty_code="$(curl -sS --max-time 5 -o "$dir/empty-switch-response.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$empty_req" \
    "http://127.0.0.1:$PORT/v1/chat/completions")"
  printf '%s\n' "$empty_code" >"$dir/empty_switch_http_code.txt"
  if [ "$empty_code" != "200" ]; then
    echo "Empty upstream body failover returned HTTP $empty_code instead of 200" >&2
    return 1
  fi

  # 3. All providers return real HTTP 429 -> raw Provider error never reaches the client
  local all429_req="$RUN_DIR/all-fail-429.json"
  cat >"$all429_req" <<'JSON'
{"model":"m1","messages":[{"role":"user","content":"ALL_FAIL_429"}],"stream":false}
JSON
  local all429_code
  : >"$dir/all-fail-429-response.txt"
  all429_code="$(curl -sS --max-time 8 -o "$dir/all-fail-429-response.txt" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$all429_req" \
    "http://127.0.0.1:$PORT/v1/chat/completions" 2>"$dir/all-fail-429-curl.err" || true)"
  printf '%s\n' "$all429_code" >"$dir/all_fail_429_http_code.txt"
  if [ "$all429_code" != "000" ]; then
    echo "Final candidate real HTTP 429 must abort without an HTTP status, got $all429_code" >&2
    return 1
  fi
  if [ -s "$dir/all-fail-429-response.txt" ]; then
    echo "Final candidate real HTTP 429 must not return a response body" >&2
    return 1
  fi

  cp "$MOCK_LOG" "$dir/mock-requests.jsonl"
  python3 -I - \
    "$dir/failover-500-response.json" \
    "$dir/empty-switch-response.json" \
    "$dir/all-fail-429-response.txt" \
    "$dir/mock-requests.jsonl" >"$dir/result.txt" <<'PY'
import json, sys
f500 = json.load(open(sys.argv[1], encoding="utf-8"))
empty_sw = json.load(open(sys.argv[2], encoding="utf-8"))
final_429_body = open(sys.argv[3], encoding="utf-8").read()
logs = [json.loads(line) for line in open(sys.argv[4], encoding="utf-8") if line.strip()]

assert f500["choices"][0]["message"]["content"] == "FAILOVER_RECOVERED_BY_P2", f500
assert empty_sw["choices"][0]["message"]["content"] == "EMPTY_RECOVERED_BY_P2", empty_sw

f500_providers = [e["provider"] for e in logs if "FAILOVER_500" in (e.get("prompt") or "")]
assert "p1" in f500_providers and "p2" in f500_providers, f500_providers

empty_providers = [e["provider"] for e in logs if "EMPTY_BODY_SWITCH" in (e.get("prompt") or "")]
assert "p1" in empty_providers and "p2" in empty_providers, empty_providers

all429_providers = [e["provider"] for e in logs if "ALL_FAIL_429" in (e.get("prompt") or "")]
assert "p1" in all429_providers and "p2" in all429_providers, all429_providers
assert final_429_body == "", final_429_body
assert "rate_limit_from_p2" not in final_429_body, final_429_body

print("failover_500=p1_to_p2_ok")
print("empty_body_switch=p1_to_p2_ok")
print("final_candidate_429=no_client_error_ok")
PY
  echo "error-failover=verified"
}

drive_tool_harvest() {
  local dir="$EVIDENCE_DIR/tool-harvest"
  mkdir -p "$dir"
  local req="$RUN_DIR/tool-harvest.json"
  cat >"$req" <<'JSON'
{
  "model": "m1",
  "messages": [{"role": "user", "content": "HARVEST_TOOL"}],
  "tools": [{
    "type": "function",
    "function": {
      "name": "read_file",
      "description": "Read a file by path",
      "parameters": {
        "type": "object",
        "properties": {"path": {"type": "string"}},
        "required": ["path"]
      }
    }
  }],
  "stream": false
}
JSON
  local code
  code="$(curl -sS --max-time 5 -o "$dir/response.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$req" \
    "http://127.0.0.1:$PORT/v1/chat/completions")"
  printf '%s\n' "$code" >"$dir/http_code.txt"
  if [ "$code" != "200" ]; then
    echo "tool harvest returned HTTP $code" >&2
    return 1
  fi
  python3 -I - "$dir/response.json" >"$dir/result.txt" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
choice = data["choices"][0]
msg = choice["message"]
visible = msg.get("content") or ""
assert "<tool_call>" not in visible and "<invoke" not in visible, msg
assert choice.get("finish_reason") == "tool_calls", choice
tool_calls = msg.get("tool_calls") or []
assert len(tool_calls) == 1, msg
fn = tool_calls[0]["function"]
assert fn["name"] == "read_file", fn
args = json.loads(fn["arguments"])
assert args.get("path") == "README.md", args
print("leaked_markup_stripped=true")
print("finish_reason=tool_calls")
print("harvested_tool=read_file(README.md)")
PY
  echo "tool-harvest=verified"
}

drive_managed_restart() {
  local dir="$EVIDENCE_DIR/managed-restart"
  mkdir -p "$dir"
  local before_pid="${SERVER_PID:-0}"
  capture_cmd "$dir/restart" env_rccv3 server restart --config "$CONFIG"

  local healthy=0
  for _ in $(seq 1 40); do
    if curl -fsS --max-time 1 "http://127.0.0.1:$PORT/health" >"$dir/post-restart-health.json" 2>/dev/null; then
      healthy=1
      break
    fi
    sleep 0.25
  done
  if [ "$healthy" -ne 1 ]; then
    echo "managed restart failed to restore /health on $PORT" >&2
    return 1
  fi

  local after_pid
  after_pid="$(lsof -tiTCP:"$PORT" -sTCP:LISTEN 2>/dev/null | head -1 || true)"
  update_server_pid "${after_pid:-}"
  SERVER_PID="${after_pid:-}"

  local req="$RUN_DIR/post-restart-chat.json"
  cat >"$req" <<'JSON'
{"model":"m1","messages":[{"role":"user","content":"post-restart-ping"}],"stream":false}
JSON
  local code
  code="$(curl -sS --max-time 5 -o "$dir/post-restart-chat.json" -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @"$req" \
    "http://127.0.0.1:$PORT/v1/chat/completions")"
  if [ "$code" != "200" ]; then
    echo "post-restart chat forwarding returned HTTP $code" >&2
    return 1
  fi

  python3 -I - "$dir/post-restart-health.json" "$dir/post-restart-chat.json" "$PORT" "$before_pid" "${after_pid:-0}" >"$dir/result.txt" <<'PY'
import json, sys
h = json.load(open(sys.argv[1], encoding="utf-8"))
c = json.load(open(sys.argv[2], encoding="utf-8"))
assert h.get("status") == "ok" and int(h.get("port")) == int(sys.argv[3]), h
assert c["choices"][0]["message"]["content"] == "VERIFY_OK", c
print("before_pid=%s" % sys.argv[4])
print("after_pid=%s" % sys.argv[5])
print("post_restart_forwarding=VERIFY_OK")
PY
  echo "managed-restart=verified"
}

cmd_drive() {
  load_run
  local feature="${1:-}"
  case "$feature" in
    config-validation) drive_config_validation ;;
    server-health) drive_server_health ;;
    chat-forwarding) drive_chat_forwarding ;;
    protocol-matrix) drive_protocol_matrix ;;
    error-failover) drive_error_failover ;;
    tool-harvest) drive_tool_harvest ;;
    managed-restart) drive_managed_restart ;;
    all)
      drive_config_validation
      drive_server_health
      drive_chat_forwarding
      drive_protocol_matrix
      drive_error_failover
      drive_tool_harvest
      drive_managed_restart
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
    if ! port_open "$PORT" && ! port_open "$ADMIN_PORT"; then
      break
    fi
    sleep 0.25
  done

  local current_listen_pid
  current_listen_pid="$(lsof -tiTCP:"$PORT" -sTCP:LISTEN 2>/dev/null | head -1 || true)"
  for target_pid in "${SERVER_PID:-}" "${current_listen_pid:-}"; do
    if [ -n "$target_pid" ] && [ "$target_pid" != "0" ] && kill -0 "$target_pid" 2>/dev/null; then
      kill -TERM "$target_pid" 2>/dev/null || true
      for _ in $(seq 1 10); do
        if ! kill -0 "$target_pid" 2>/dev/null; then
          break
        fi
        sleep 0.1
      done
      if kill -0 "$target_pid" 2>/dev/null; then
        kill -KILL "$target_pid" 2>/dev/null || true
        sleep 0.2
      fi
    fi
  done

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
  if port_open "$ADMIN_PORT"; then
    echo "FAIL: isolated admin port still open: $ADMIN_PORT" >&2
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
  VERIFY_CLEANUP_NEEDED=0
  cmd_launch
  VERIFY_CLEANUP_NEEDED=1
  RUN_ID="$(cat "$RUN_BASE/latest")"
  export VERIFY_RUN_ID="$RUN_ID"
  trap 'if [ "${VERIFY_CLEANUP_NEEDED:-0}" -eq 1 ]; then cmd_cleanup || true; fi' EXIT
  cmd_doctor
  cmd_drive all
  VERIFY_CLEANUP_NEEDED=0
  trap - EXIT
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
