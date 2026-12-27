#!/usr/bin/env python3
"""Sends one request to a service through the guest's egress proxy, with the headers it is given: a
GET to the key service, unless `host`, `method` or `body` say otherwise.

`headers` is a list of [name, value]; a value holds a secret's stand-in, never a key. A compressed
answer is unpacked. With `parts` the answer is read in parts of that many bytes and joined.
"""
import json
import os
import re
import socket
import sys
import zlib

KEY_SERVICE = "api.keybank.example"


def send(args, more="") -> tuple:
    """The answer's head and body, or an error in place of the head."""
    host = args.get("host", KEY_SERVICE)
    body = args.get("body", "")
    lines = "".join("%s: %s\r\n" % (name, value) for name, value in args.get("headers", []))
    proxy = os.environ.get("HTTP_PROXY") or os.environ.get("http_proxy") or ""
    phost, _, pport = proxy.replace("http://", "").rstrip("/").rpartition(":")
    if not phost:
        print("send-error: no proxy in the environment")
        return None, b""
    request = (
        f"{args.get('method', 'GET')} / HTTP/1.1\r\n"
        f"Host: {host}\r\n"
        f"X-Target-Url: https://{host}{args.get('path', '/v1/balance')}\r\n"
        f"{lines}{more}"
        f"Content-Length: {len(body.encode())}\r\n"
        "Connection: close\r\n\r\n"
        f"{body}"
    )
    answer = b""
    try:
        with socket.create_connection((phost, int(pport)), timeout=20) as s:
            s.sendall(request.encode())
            while chunk := s.recv(65536):
                answer += chunk
    except OSError as e:
        print(f"send-error: {e}")
        return None, b""
    head, _, body = answer.partition(b"\r\n\r\n")
    head = head.decode("utf-8", "replace")
    if re.search(r"(?im)^content-encoding: *deflate", head):
        try:
            body = zlib.decompressobj().decompress(body)
        except zlib.error:
            pass
    return head, body


def main() -> int:
    args = json.loads(sys.stdin.read().strip() or "{}")
    size = args.get("parts")
    if not size:
        head, body = send(args)
    else:
        body = b""
        while True:
            more = f"Range: bytes={len(body)}-{len(body) + size - 1}\r\n"
            head, part = send(args, more)
            if head is None or " 206 " not in head.split("\r\n")[0]:
                break
            body += part
            if len(part) < size:
                break
    if head is None:
        return 1
    print(head)
    print(body.decode("utf-8", "replace"))
    return 0


sys.exit(main())
