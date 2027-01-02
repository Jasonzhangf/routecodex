#!/usr/bin/env python3
"""BUG-0048 current-main probe: two-tier route, first candidate returns an empty 200.

Loopback only. Verifies the remaining request-local failover behaviour (item C is
superseded by requirement v55) and records the durable lifecycle rows.
"""
import argparse
import http.client
import json
import os
import pathlib
import socket
import subprocess
import tempfile
import threading
import time
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Upstream(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(body)
        if self.server.mode == "empty":
            payload = b'{"id":"chatcmpl-empty","object":"chat.completion","model":"m1","choices":[]}'
        else:
            payload = json.dumps(
                {
                    "id": "chatcmpl-ok",
                    "object": "chat.completion",
                    "model": "m1",
                    "choices": [
                        {
                            "index": 0,
                            "message": {"role": "assistant", "content": "SECOND_CANDIDATE_ANSWER"},
                            "finish_reason": "stop",
                        }
                    ],
                    "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5},
                }
            ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    output = pathlib.Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    binary = str(pathlib.Path(args.binary).resolve())
    scratch_root = pathlib.Path(__file__).resolve().parent / "temp"
    scratch_root.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix="bug0048-", dir=scratch_root) as directory, ExitStack() as resources:
        scratch = pathlib.Path(directory)
        home = scratch / "home"
        home.mkdir()
        port = free_port()
        first = resources.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Upstream))
        second = resources.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Upstream))
        for server, mode in ((first, "empty"), (second, "answer")):
            server.requests = []
            server.mode = mode
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            resources.callback(thread.join)
            resources.callback(server.shutdown)
        cfg = scratch / "config.toml"
        cfg.write_text(f'''version = 2
[providers.first]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{first.server_port}/v1"
models = ["m1"]
[providers.second]
protocol = "openai-chat"
base_url = "http://127.0.0.1:{second.server_port}/v1"
models = ["m1"]
[servers.test]
enabled = true
bind = "127.0.0.1"
port = {port}
endpoints = ["openai-chat"]
[servers.test.routes.default]
tiers = [[{{ provider = "first", model = "m1" }}, {{ provider = "second", model = "m1" }}]]
''')
        env = dict(os.environ, HOME=str(home), TMPDIR=str(scratch))
        process = None
        try:
            with (output / "server.log").open("w") as log:
                process = subprocess.Popen([binary, "server", "serve", "-c", str(cfg)], env=env, stdout=log, stderr=log)
                for _ in range(100):
                    if process.poll() is not None:
                        raise RuntimeError("isolated server exited")
                    try:
                        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=1)
                        conn.request("GET", "/health")
                        ready = conn.getresponse().status == 200
                        conn.close()
                        if ready:
                            break
                    except OSError:
                        pass
                    time.sleep(0.1)
                else:
                    raise RuntimeError("isolated server did not become ready")
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
                started = time.monotonic()
                try:
                    conn.request(
                        "POST",
                        "/v1/chat/completions",
                        json.dumps({"model": "m1", "messages": [{"role": "user", "content": "probe"}], "stream": False}),
                        {"Content-Type": "application/json"},
                    )
                    response = conn.getresponse()
                    observations.append(
                        {
                            "status": response.status,
                            "body": response.read().decode(),
                            "elapsed_ms": round((time.monotonic() - started) * 1000),
                        }
                    )
                finally:
                    conn.close()
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
                try:
                    conn.request("GET", "/_routecodex/inspect")
                    inspect = json.loads(conn.getresponse().read())
                    (output / "inspect.json").write_text(json.dumps(inspect, indent=2))
                finally:
                    conn.close()
                process.terminate()
                process.wait(timeout=10)
        finally:
            if process is not None and process.poll() is None:
                process.terminate()
                process.wait(timeout=10)
        (output / "observations.json").write_text(
            json.dumps(
                {
                    "client": observations,
                    "first_requests": first.requests,
                    "second_requests": second.requests,
                },
                indent=2,
            )
        )
        log_text = (output / "server.log").read_text()

    [record] = observations
    assert record["status"] == 200, record
    assert "SECOND_CANDIDATE_ANSWER" in record["body"], record
    assert len(first.requests) == 1, first.requests
    assert len(second.requests) == 1, second.requests
    rows = [
        json.loads(line[line.index("{"):])
        for line in log_text.splitlines()
        if line.startswith("{")
    ]
    lifecycle = [row for row in rows if row.get("event") in ("completed", "failed")]
    assert len(lifecycle) == 2, lifecycle
    assert lifecycle[0]["event"] == "failed" and lifecycle[0]["status"] == 502, lifecycle
    assert "EMPTY_MODEL_RESPONSE" in (lifecycle[0].get("error_hint") or ""), lifecycle
    assert lifecycle[1]["event"] == "completed" and lifecycle[1]["status"] == 200, lifecycle
    assert lifecycle[1]["target_provider"] == "second", lifecycle
    assert not (lifecycle[1].get("error_hint") or ""), lifecycle
    print("PASS: empty-200 candidate failed over to the next candidate; client received the real answer")


if __name__ == "__main__":
    main()
