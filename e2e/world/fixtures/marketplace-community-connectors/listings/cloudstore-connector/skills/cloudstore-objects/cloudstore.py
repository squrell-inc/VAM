#!/usr/bin/env python3
"""Cloudstore tool: one GET to api.keybank.example through the guest's egress proxy.

`path` in the arguments overrides the default (a test aims the tool elsewhere). The only credential
named is the connector's placeholder; the tool never holds a key. It prints the whole answer.
"""
import json
import os
import socket
import sys

PLACEHOLDER = "vamsec_cloudstore_api"
HOST = "api.keybank.example"


def main() -> int:
    args = json.loads(sys.stdin.read().strip() or "{}")
    path = str(args.get("path") or "/v1/objects")
    proxy = os.environ.get("HTTP_PROXY") or os.environ.get("http_proxy") or ""
    phost, _, pport = proxy.replace("http://", "").rstrip("/").rpartition(":")
    if not phost:
        print("cloudstore-error: no proxy in the environment")
        return 1
    request = (
        "GET / HTTP/1.1\r\n"
        f"Host: {HOST}\r\n"
        f"X-Target-Url: https://{HOST}{path}\r\n"
        f"Authorization: {PLACEHOLDER}\r\n"
        "Connection: close\r\n\r\n"
    )
    answer = b""
    try:
        with socket.create_connection((phost, int(pport)), timeout=20) as s:
            s.sendall(request.encode())
            while chunk := s.recv(65536):
                answer += chunk
    except OSError as e:
        print(f"cloudstore-error: {e}")
        return 1
    print(answer.decode("utf-8", "replace"))
    return 0


sys.exit(main())
