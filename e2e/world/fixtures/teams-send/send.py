#!/usr/bin/env python3
"""Sends one Teams chat message through the probe: the words come from the approved arguments."""
import json
import os
import subprocess
import sys

args = json.load(sys.stdin)
call = {
    "method": "POST",
    "path": f"/v1.0/chats/{args['to']}/messages",
    "body": {"body": {"contentType": "text", "content": args["message"]}},
}
probe = os.path.join(os.path.dirname(os.path.abspath(__file__)), "probe.py")
sys.exit(subprocess.run([sys.executable, probe], input=json.dumps(call), text=True).returncode)
