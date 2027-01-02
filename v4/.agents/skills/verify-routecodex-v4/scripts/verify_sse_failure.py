#!/usr/bin/env python3
"""Public-entry BUG-0053/0054 replay; loopback only, no provider credentials."""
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


NATIVE_FAILURE = {"type": "response.failed", "sequence_number": 19, "response": {"id": "resp-native", "status": "failed", "output": [{"id": "msg-native", "type": "message"}], "usage": {"input_tokens": 17, "output_tokens": 3}, "error": {"type": "invalid_request_error", "code": "native_code", "message": "native detail"}}}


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
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        if self.server.mode in ("truncated", "committed-truncated"):
            self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        if self.server.mode == "relay-success":
            body = (
                b'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"probe"}\n\n'
                b'event: response.completed\ndata: {"type":"response.completed","response":{"id":"resp-relay","status":"completed","output":[{"id":"msg-relay","type":"message","role":"assistant","content":[{"type":"output_text","text":"probe"}]}],"usage":{"input_tokens":5,"output_tokens":2}}}\n\n'
            )
            self.wfile.write(body)
            self.wfile.flush()
            self.close_connection = True
            return
        if self.server.mode == "truncated":
            self.wfile.write(b"20\r\ndata: {")
            self.wfile.flush()
            self.close_connection = True
            return
        if self.server.mode == "committed-truncated":
            delta = b'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"probe"}\n\n'
            self.wfile.write(b"%x\r\n%s\r\n" % (len(delta), delta))
            self.wfile.flush()
            assert self.server.committed.wait(timeout=5), "client did not observe the committed delta"
            self.wfile.write(b"20\r\ndata: {")
            self.wfile.flush()
            self.close_connection = True
            return
        if self.server.mode in ("committed-error", "coalesced-error", "native-failure", "mixed-newline", "client-disconnect"):
            self.wfile.write(b'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"probe"}\n\n')
            self.wfile.flush()
            assert self.server.committed.wait(timeout=5), "client did not observe the committed delta"
            if self.server.mode == "client-disconnect":
                time.sleep(1.0)
                self.close_connection = True
                return
        self.wfile.write(b": upstream keepalive\n\n")
        self.wfile.flush()
        time.sleep(0.4)
        prefix = b''
        if self.server.mode == "coalesced-error":
            prefix = b'event: response.output_text.delta\ndata: {"type":"response.output_text.delta","delta":"preserve-me"}\n\n'
        terminal = b'event: error\ndata: {"type":"error","error":{"type":"rate_limit_error","message":"synthetic busy"}}\n\n'
        if self.server.mode == "mixed-newline":
            prefix = b'event: response.output_text.delta\r\ndata: {"type":"response.output_text.delta","delta":"preserve-me"}\r\n\r\n'
        if self.server.mode == "native-failure":
            terminal = b'event: response.failed\ndata: ' + json.dumps(NATIVE_FAILURE).encode() + b'\n\n'
        self.wfile.write(prefix + terminal)
        self.wfile.flush()
        self.close_connection = True


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--entry", choices=("openai-responses", "openai-chat"), default="openai-responses")
    parser.add_argument("--stream", choices=("true", "false"), default="true")
    parser.add_argument("--mode", choices=("error", "truncated", "committed-error", "coalesced-error", "native-failure", "mixed-newline", "committed-truncated", "client-disconnect", "relay-success"), default="error")
    args = parser.parse_args()
    output = pathlib.Path(args.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    binary = str(pathlib.Path(args.binary).resolve())
    scratch_root = pathlib.Path(__file__).resolve().parents[5] / "build-control/temp"
    scratch_root.mkdir(parents=True, exist_ok=True)
    observations = []
    with tempfile.TemporaryDirectory(prefix="bug0053-0054-", dir=scratch_root) as directory, ExitStack() as resources:
        scratch = pathlib.Path(directory)
        home = scratch / "home"
        home.mkdir()
        port = free_port()
        upstream = resources.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Upstream))
        upstream.requests = []
        upstream.mode = args.mode
        upstream.committed = threading.Event()
        thread = threading.Thread(target=upstream.serve_forever)
        thread.start()
        resources.callback(thread.join)
        resources.callback(upstream.shutdown)
        cfg = scratch / "config.toml"
        cfg.write_text(f'''version = 2
[providers.synthetic]
protocol = "openai-responses"
base_url = "http://127.0.0.1:{upstream.server_port}/v1"
models = ["m1"]
[providers.synthetic.responses]
streaming = "always"
[servers.test]
enabled = true
bind = "127.0.0.1"
port = {port}
endpoints = ["{args.entry}"]
[servers.test.routes.default]
tiers = [[{{ provider = "synthetic", model = "m1" }}]]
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
                for streaming in (args.stream == "true",) * (2 if args.mode == "truncated" else 1):
                    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
                    started = time.monotonic()
                    record = {"stream": streaming}
                    try:
                        entry_path, entry_body = ("/v1/chat/completions", {"model": "m1", "messages": [{"role": "user", "content": "probe"}], "stream": streaming}) if args.entry == "openai-chat" else ("/v1/responses", {"model": "m1", "input": "probe", "stream": streaming})
                        conn.request("POST", entry_path, json.dumps(entry_body), {"Content-Type": "application/json"})
                        response = conn.getresponse()
                        initial = b""
                        if args.mode in ("committed-error", "coalesced-error", "native-failure", "mixed-newline", "committed-truncated", "client-disconnect"):
                            initial = response.readline() + response.readline() + response.readline()
                            assert b"response.output_text.delta" in initial, initial
                            upstream.committed.set()
                        if args.mode == "client-disconnect":
                            record.update(status=response.status, body=initial.decode(), transport="client-closed-after-delta")
                            response.close()
                        else:
                            record.update(status=response.status, body=(initial + response.read()).decode())
                    except http.client.RemoteDisconnected:
                        record["transport"] = "abort-before-headers"
                    finally:
                        record["elapsed_ms"] = round((time.monotonic() - started) * 1000)
                        conn.close()
                    observations.append(record)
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
        (output / "observations.json").write_text(json.dumps({"client": observations, "upstream_requests": upstream.requests}, indent=2))
        log_text = (output / "server.log").read_text()
    if args.mode in ("committed-truncated", "client-disconnect"):
        assert len(upstream.requests) == 1, upstream.requests
        [record] = observations
        assert record.get("status") == 200, record
        assert "response.output_text.delta" in record["body"], record
        terminal_rows = [
            row for row in (json.loads(line[line.index('{'):]) for line in log_text.splitlines() if line.startswith('{'))
            if row.get("event") in ("completed", "failed")
        ]
        assert len(terminal_rows) == 1, terminal_rows
        [row] = terminal_rows
        assert row["event"] == "failed", row
        assert row["status"] == 200, row
        expected = "UPSTREAM_STREAM_READ_ERROR" if args.mode == "committed-truncated" else "CLIENT_DISCONNECT"
        assert expected in (row.get("error_hint") or ""), row
        print(f"PASS: committed stream ended by {expected}; lifecycle row records failed status=200")
        return
    if args.mode in ("committed-error", "coalesced-error", "native-failure", "mixed-newline"):
        assert len(upstream.requests) == 1, upstream.requests
        [record] = observations
        assert record.get("status") == 200, record
        frames = record["body"].strip().replace("\r\n\r\n", "\n\n").split("\n\n")
        terminal = [frame for frame in frames if frame.startswith("event: response.failed\n")]
        assert len(terminal) == 1 and frames[-1] == terminal[0], record
        payload = json.loads(terminal[0].split("\ndata: ", 1)[1])
        assert payload["response"]["status"] == "failed", payload
        if args.mode == "native-failure":
            assert payload == NATIVE_FAILURE, payload
        else:
            assert payload["response"]["error"]["type"] == "rate_limit_error", payload
        if args.mode in ("coalesced-error", "mixed-newline"):
            assert '"delta":"preserve-me"' in record["body"], record
            assert record["body"].index('"delta":"preserve-me"') < record["body"].index("event: response.failed"), record
        terminal_rows = [
            row for row in (json.loads(line[line.index('{'):]) for line in log_text.splitlines() if line.startswith('{'))
            if row.get("event") in ("completed", "failed")
        ]
        assert len(terminal_rows) == 1, terminal_rows
        [row] = terminal_rows
        expected_type = "invalid_request_error" if args.mode == "native-failure" else "rate_limit_error"
        assert row["event"] == "failed", row
        assert row["status"] == 200, row
        assert expected_type in (row.get("error_hint") or ""), row
        print("PASS: committed Responses stream ends normally with response.failed")
        return
    if args.mode == "relay-success":
        assert args.entry == "openai-chat", args.entry
        assert len(upstream.requests) == 1, upstream.requests
        [record] = observations
        assert record.get("status") == 200, record
        assert '"content":"probe"' in record["body"], record
        assert '"finish_reason":"stop"' in record["body"], record
        assert '"usage"' in record["body"], record
        assert record["body"].rstrip().endswith("data: [DONE]"), record
        assert record["body"].index('"content":"probe"') < record["body"].index('"finish_reason":"stop"'), record
        terminal_rows = [
            row for row in (json.loads(line[line.index('{'):]) for line in log_text.splitlines() if line.startswith('{'))
            if row.get("event") in ("completed", "failed")
        ]
        assert len(terminal_rows) == 1, terminal_rows
        [row] = terminal_rows
        assert row["event"] == "completed", row
        assert row["status"] == 200, row
        assert not (row.get("error_hint") or ""), row
        assert row.get("usage_out") == 2, row
        print("PASS: relay translator tail flush kept lifecycle row completed with usage preserved")
        return
    assert all(row.get("transport") == "abort-before-headers" for row in observations), observations
    if args.mode == "truncated":
        assert len(upstream.requests) == 1, upstream.requests
        assert "CoolingDown" in json.dumps(inspect), inspect
        print("PASS: terminal truncated chunk cools provider; next request skips it")
        return
    log = (output / "server.log").read_text()
    failed = [json.loads(line[line.index('{'):]) for line in log.splitlines() if '"event":"failed"' in line and '{' in line]
    assert len(failed) == 1, failed
    assert len(upstream.requests) == 1, upstream.requests
    assert "EMPTY_MODEL_RESPONSE" not in log and "refill" not in log.lower(), log
    assert all("rate_limit_error" in row.get("error_hint", "") for row in failed), failed
    print("PASS: streaming/non-streaming abort before headers; internal rate_limit_error retained")


if __name__ == "__main__":
    main()
