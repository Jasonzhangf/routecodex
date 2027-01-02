#!/usr/bin/env python3
"""Loopback pass-through recorder between the V4 entry and the local 8100 model.

Records every upstream request body and response byte to <out>/req-N.json and
<out>/resp-N.txt so the client request, the upstream request, the upstream
response and the final client projection can be compared field by field.
"""
import http.server
import json
import sys
import threading
import urllib.request
from pathlib import Path

UPSTREAM = "http://127.0.0.1:8100"
out_dir = Path(sys.argv[2])
out_dir.mkdir(parents=True, exist_ok=True)
lock = threading.Lock()
counter = {"n": 0}


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        with lock:
            counter["n"] += 1
            n = counter["n"]
        (out_dir / f"req-{n}.json").write_bytes(body)
        req = urllib.request.Request(
            f"{UPSTREAM}{self.path}",
            data=body,
            headers={"Content-Type": "application/json", "Authorization": self.headers.get("Authorization") or ""},
            method="POST",
        )
        resp = urllib.request.urlopen(req, timeout=900)
        raw = resp.read()
        (out_dir / f"resp-{n}.txt").write_bytes(raw)
        self.send_response(resp.status)
        self.send_header("Content-Type", resp.headers.get("Content-Type", "application/json"))
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


if __name__ == "__main__":
    server = http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler)
    server.serve_forever()
