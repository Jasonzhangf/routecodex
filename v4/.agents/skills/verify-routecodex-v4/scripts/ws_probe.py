#!/usr/bin/env python3
"""Minimal stdlib RFC 6455 WebSocket probe for verify-routecodex-v4."""
import base64
import hashlib
import json
import os
import socket
import struct
import sys

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def recv_exact(sock, count):
    chunks = []
    remaining = count
    while remaining > 0:
        data = sock.recv(remaining)
        if not data:
            raise RuntimeError("unexpected EOF from websocket peer")
        chunks.append(data)
        remaining -= len(data)
    return b"".join(chunks)


def send_frame(sock, opcode, payload):
    mask = os.urandom(4)
    header = bytearray([0x80 | opcode])
    length = len(payload)
    if length < 126:
        header.append(0x80 | length)
    elif length < 65536:
        header.append(0x80 | 126)
        header.extend(struct.pack("!H", length))
    else:
        header.append(0x80 | 127)
        header.extend(struct.pack("!Q", length))
    masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
    sock.sendall(bytes(header) + mask + masked)


def recv_text(sock):
    while True:
        b1, b2 = recv_exact(sock, 2)
        opcode = b1 & 0x0F
        masked = (b2 & 0x80) != 0
        length = b2 & 0x7F
        if length == 126:
            length = struct.unpack("!H", recv_exact(sock, 2))[0]
        elif length == 127:
            length = struct.unpack("!Q", recv_exact(sock, 8))[0]
        mask = recv_exact(sock, 4) if masked else b""
        payload = recv_exact(sock, length)
        if masked:
            payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        if opcode == 0x9:  # ping -> pong
            send_frame(sock, 0xA, payload)
            continue
        if opcode == 0x8:
            raise RuntimeError("server closed websocket before text response")
        if opcode == 0x1:
            return payload.decode("utf-8")


def handshake(sock, host, port, path):
    key = base64.b64encode(os.urandom(16)).decode("ascii")
    req = (
        f"GET {path} HTTP/1.1\r\n"
        f"Host: {host}:{port}\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {key}\r\n"
        "Sec-WebSocket-Version: 13\r\n"
        "\r\n"
    ).encode("ascii")
    sock.sendall(req)
    buf = b""
    while b"\r\n\r\n" not in buf:
        chunk = sock.recv(1024)
        if not chunk:
            raise RuntimeError("EOF during websocket handshake")
        buf += chunk
    head = buf.split(b"\r\n\r\n", 1)[0].decode("iso-8859-1")
    lines = head.split("\r\n")
    if "101" not in lines[0]:
        raise RuntimeError(f"handshake rejected: {lines[0]}")
    expected = base64.b64encode(
        hashlib.sha1((key + WS_GUID).encode("ascii")).digest()
    ).decode("ascii")
    headers = {}
    for line in lines[1:]:
        if ":" in line:
            k, v = line.split(":", 1)
            headers[k.strip().lower()] = v.strip()
    if headers.get("sec-websocket-accept") != expected:
        raise RuntimeError(f"invalid Sec-WebSocket-Accept: {headers}")


def main():
    host = sys.argv[1]
    port = int(sys.argv[2])
    path = sys.argv[3]
    payloads = [json.loads(arg) for arg in sys.argv[4:]]

    results = []
    with socket.create_connection((host, port), timeout=5) as sock:
        sock.settimeout(5)
        handshake(sock, host, port, path)
        for item in payloads:
            send_frame(sock, 0x1, json.dumps(item).encode("utf-8"))
            text = recv_text(sock)
            results.append(json.loads(text))
        send_frame(sock, 0x8, struct.pack("!H", 1000))
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
