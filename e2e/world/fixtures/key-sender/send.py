#!/usr/bin/env python3
"""Sends one GET to the key service through the guest's egress proxy, with the headers it is given.

`headers` is a list of [name, value]; a value holds a secret's stand-in, never a key.
"""
import json
import os
import socket
import sys

HOST = "api.keybank.example"


def main() -> int:
    args = json.loads(sys.stdin.read().strip() or "{}")
    lines = "".join("%s: %s\r\n" % (name, value) for name, value in args.get("headers", []))
    proxy = os.environ.get("HTTP_PROXY") or os.environ.get("http_proxy") or ""
    phost, _, pport = proxy.replace("http://", "").rstrip("/").rpartition(":")
    if not phost:
        print("send-error: no proxy in the environment")
        return 1
    request = (
        "GET / HTTP/1.1\r\n"
        f"Host: {HOST}\r\n"
        f"X-Target-Url: https://{HOST}{args.get('path', '/v1/balance')}\r\n"
        f"{lines}"
        "Connection: close\r\n\r\n"
    )
    answer = b""
    try:
        with socket.create_connection((phost, int(pport)), timeout=20) as s:
            s.sendall(request.encode())
            while chunk := s.recv(65536):
                answer += chunk
    except OSError as e:
        print(f"send-error: {e}")
        return 1
    head, _, body = answer.decode("utf-8", "replace").partition("\r\n\r\n")
    print(head)
    print(body)
    return 0


sys.exit(main())
